//! The profile editor's "Shaders" group: the profile's custom shader chain in
//! order, built from the shader library folder (an "Add Shader" list of its
//! names, "Import…" and "Open Folder"), the animation mode and "Reload
//! Shaders". Edits go to the draft until Apply; file statuses come from the
//! running app through [`ShaderStatusSource`] and describe the applied profile.
//! The editor never touches GL or the loader, and adds library names only:
//! path entries come from the config file.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use gtk4::prelude::*;
use libadwaita as adw;
use libadwaita::prelude::*;
use tililix_core::config::shader_entry_text;
use tililix_core::profile::{library_entry_text, MAX_SHADERS};
use tililix_core::{ShaderAnimation, ShaderPath};
use tililix_render::text::display_safe;

use super::{profile_editor, DraftState, ProfileEdit};
use crate::shader_library::{ImportError, Imported};

/// One file row's status for the applied profile.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum FileStatus {
    /// Read; its chain is compiling.
    Pending,
    Ready,
    /// An optional (`?`) file that does not exist.
    Skipped,
    /// The first mapped error line, then the next ones.
    Failed {
        first: String,
        more: Vec<String>,
    },
}

/// What the editor reads from the running app; the editor never touches GL or the loader.
pub(crate) trait ShaderStatusSource {
    /// Per file of the applied `profile`, in list order; empty when unknown.
    fn files(&self, profile: &str) -> Vec<FileStatus>;
    /// "Reload Shaders": a fresh generation for the applied `profile`.
    fn reload(&self, profile: &str);
    /// `changed(profile)` runs on the main thread after a status of `profile` moved; stops
    /// when the returned watch drops.
    fn watch(&self, changed: Box<dyn Fn(&str)>) -> StatusWatch;
}

/// Runs its closure once on drop.
pub(crate) struct StatusWatch(pub(crate) Option<Box<dyn FnOnce()>>);

impl StatusWatch {
    /// A watch that runs `on_drop` once when it goes.
    pub(crate) fn new(on_drop: impl FnOnce() + 'static) -> Self {
        Self(Some(Box::new(on_drop)))
    }
}

impl Drop for StatusWatch {
    /// Runs the closure, if any is left.
    fn drop(&mut self) {
        if let Some(stop) = self.0.take() {
            stop();
        }
    }
}

/// The status source the editor holds.
pub(crate) type ShaderStatus = Rc<dyn ShaderStatusSource>;

/// No running app behind the editor: no statuses, reload does nothing.
#[cfg(test)]
pub(crate) struct NoShaderStatus;

#[cfg(test)]
impl ShaderStatusSource for NoShaderStatus {
    /// Always empty: every status is unknown.
    fn files(&self, _profile: &str) -> Vec<FileStatus> {
        Vec::new()
    }
    /// Nothing to reload.
    fn reload(&self, _profile: &str) {}
    /// Never calls back.
    fn watch(&self, _changed: Box<dyn Fn(&str)>) -> StatusWatch {
        StatusWatch(None)
    }
}

/// The app's status source: the shader registry.
pub(super) fn status_source() -> ShaderStatus {
    crate::shaders::registry()
}

/// The Animation combo's entries, in [`animation_index`] order.
const ANIMATION_LABELS: [&str; 3] = ["Off", "When focused", "Always"];

/// Error lines a failed row's tooltip shows after the entry, past the subtitle's.
const TOOLTIP_LINES: usize = 4;

/// The Animation combo's index for `mode`.
fn animation_index(mode: ShaderAnimation) -> u32 {
    match mode {
        ShaderAnimation::Off => 0,
        ShaderAnimation::Focused => 1,
        ShaderAnimation::Always => 2,
    }
}

/// The mode at a combo index; out of range gives the default.
fn animation_at(index: u32) -> ShaderAnimation {
    match index {
        0 => ShaderAnimation::Off,
        2 => ShaderAnimation::Always,
        _ => ShaderAnimation::Focused,
    }
}

/// The row title: the library name for a name entry, the entry as written for a path; without
/// control or bidi characters (a file name may hold any).
fn file_title(entry: &ShaderPath) -> String {
    match entry.library_name() {
        Some(name) => display_safe(name),
        None => display_safe(&shader_entry_text(entry)),
    }
}

/// The library names the "Add Shader" list offers: those no chain entry names (`?name`
/// included), in library order.
fn available_names(library: &[String], chain: &[ShaderPath]) -> Vec<String> {
    library
        .iter()
        .filter(|name| {
            !chain
                .iter()
                .any(|e| e.library_name() == Some(name.as_str()))
        })
        .cloned()
        .collect()
}

/// What adding a library name to the chain did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AddOutcome {
    Added,
    /// The chain already names it: nothing to do.
    InChain,
    /// The chain holds [`MAX_SHADERS`] entries.
    Full,
}

/// Appends the entry naming the library shader `name` (see [`library_entry_text`]) unless the
/// chain already names it or holds 16 entries.
fn push_library_name(list: &mut Vec<ShaderPath>, name: &str) -> AddOutcome {
    if list.iter().any(|e| e.library_name() == Some(name)) {
        return AddOutcome::InChain;
    }
    if list.len() >= MAX_SHADERS {
        return AddOutcome::Full;
    }
    match ShaderPath::parse(&library_entry_text(name)) {
        Ok(entry) => {
            list.push(entry);
            AddOutcome::Added
        }
        // Listed and imported names pass the name rules; nothing to add otherwise.
        Err(_) => AddOutcome::InChain,
    }
}

/// The library folder as the editor shows it: `~/…` under `home`, plain text.
fn folder_label(folder: &Path, home: Option<&Path>) -> String {
    let under_home = home
        .filter(|h| !h.as_os_str().is_empty())
        .and_then(|h| folder.strip_prefix(h).ok());
    let text = match under_home {
        Some(rest) => format!("~/{}", rest.display()),
        None => folder.display().to_string(),
    };
    display_safe(&text)
}

/// What one draft row shows.
#[derive(Debug, Clone, PartialEq, Eq)]
enum RowState {
    /// Not in the applied profile's list: added or changed in the draft.
    NotApplied,
    /// Applied, but the app reports no status for it.
    Unknown,
    Status(FileStatus),
}

/// Each draft entry's state. The k-th occurrence of an entry takes the status of its k-th
/// occurrence in `applied`, so reordering in the draft keeps statuses.
fn row_states(
    draft: &[ShaderPath],
    applied: Option<&[ShaderPath]>,
    statuses: &[FileStatus],
) -> Vec<RowState> {
    let Some(applied) = applied else {
        return vec![RowState::NotApplied; draft.len()];
    };
    let mut taken = vec![false; applied.len()];
    let mut states = Vec::with_capacity(draft.len());
    for entry in draft {
        let slot = (0..applied.len()).find(|&j| !taken[j] && applied[j] == *entry);
        states.push(match slot {
            None => RowState::NotApplied,
            Some(j) => {
                taken[j] = true;
                statuses
                    .get(j)
                    .cloned()
                    .map_or(RowState::Unknown, RowState::Status)
            }
        });
    }
    states
}

/// "Failed: <file>" for the first failed row, else how many files the draft lists.
fn expander_subtitle(draft: &[ShaderPath], states: &[RowState]) -> String {
    let failed = draft.iter().zip(states).find_map(|(entry, state)| {
        matches!(state, RowState::Status(FileStatus::Failed { .. })).then_some(entry)
    });
    if let Some(entry) = failed {
        return format!("Failed: {}", file_title(entry));
    }
    match draft.len() {
        0 => "None".to_owned(),
        1 => "1 shader".to_owned(),
        n => format!("{n} shaders"),
    }
}

/// A file row's text: plain text, never markup.
#[derive(Debug, Clone, PartialEq, Eq)]
struct RowText {
    subtitle: String,
    tooltip: Option<String>,
    /// Icon name and its accessible label.
    icon: Option<(&'static str, &'static str)>,
}

/// The subtitle is the status only (never the name, which is the title); the tooltip shows
/// the entry as written, then a failure's next lines. The entry is shown without control or
/// bidi characters; failure lines arrive already cleaned.
fn row_text(entry: &ShaderPath, state: &RowState) -> RowText {
    let written = display_safe(&shader_entry_text(entry));
    let status = |subtitle: &str, icon| RowText {
        subtitle: subtitle.to_owned(),
        tooltip: Some(written.clone()),
        icon,
    };
    match state {
        RowState::NotApplied => status("Not applied yet", None),
        RowState::Unknown => status("", None),
        RowState::Status(FileStatus::Pending) => status(
            "Compiling…",
            Some(("content-loading-symbolic", "Compiling")),
        ),
        RowState::Status(FileStatus::Ready) => {
            status("Ready", Some(("object-select-symbolic", "Ready")))
        }
        RowState::Status(FileStatus::Skipped) => status(
            "Skipped: file not found",
            Some(("action-unavailable-symbolic", "Skipped: file not found")),
        ),
        RowState::Status(FileStatus::Failed { first, more }) => RowText {
            subtitle: first.clone(),
            tooltip: Some(
                std::iter::once(&written)
                    .chain(more.iter().take(TOOLTIP_LINES))
                    .cloned()
                    .collect::<Vec<_>>()
                    .join("\n"),
            ),
            icon: Some(("dialog-error-symbolic", "Failed")),
        },
    }
}

/// The shader library as the editor sees it: the app's goes to disk and opens dialogs; tests
/// fake it.
pub(crate) trait ShaderLibrarySource {
    /// The library's names, sorted; a listing problem is logged, not shown.
    fn names(&self) -> Vec<String>;
    /// The library folder.
    fn folder(&self) -> PathBuf;
    /// Asks the user for a file to import, over `anchor`'s window.
    fn pick_import(&self, anchor: &gtk4::Widget, chosen: Box<dyn FnOnce(PathBuf)>);
    /// Copies `source` into the library (off the main thread in the app); `done` runs on the
    /// main thread.
    fn import(
        &self,
        source: &Path,
        replace: bool,
        done: Box<dyn FnOnce(Result<Imported, ImportError>)>,
    );
    /// Asks whether to replace the library's shader `name`, over `anchor`'s window.
    fn confirm_replace(&self, anchor: &gtk4::Widget, name: &str, done: Box<dyn FnOnce(bool)>);
    /// Creates the folder when missing and opens it in the file manager.
    fn open_folder(&self) -> Result<(), String>;
}

/// The library source the editor holds.
pub(crate) type ShaderLibrary = Rc<dyn ShaderLibrarySource>;

/// The app's library: `$XDG_CONFIG_HOME/tililix/shaders`.
struct DiskLibrary;

impl ShaderLibrarySource for DiskLibrary {
    /// Lists the folder now; a warning goes to the log.
    fn names(&self) -> Vec<String> {
        let listing = crate::shader_library::list(&self.folder());
        if let Some(warning) = listing.warning {
            log::warn!("{warning}");
        }
        listing.names
    }

    /// Follows `XDG_CONFIG_HOME` at each call, like the config file.
    fn folder(&self) -> PathBuf {
        crate::shader_library::library_dir()
    }

    /// `gtk::FileDialog` with "GLSL shaders" first, then "All files".
    fn pick_import(&self, anchor: &gtk4::Widget, chosen: Box<dyn FnOnce(PathBuf)>) {
        let glsl = gtk4::FileFilter::new();
        glsl.set_name(Some("GLSL shaders"));
        glsl.add_pattern("*.glsl");
        let all = gtk4::FileFilter::new();
        all.set_name(Some("All files"));
        all.add_pattern("*");
        let filters = gio::ListStore::new::<gtk4::FileFilter>();
        filters.append(&glsl);
        filters.append(&all);
        let dialog = gtk4::FileDialog::builder()
            .title("Import Shader")
            .accept_label("Import")
            .modal(true)
            .filters(&filters)
            .default_filter(&glsl)
            .build();
        let parent = anchor.root().and_downcast::<gtk4::Window>();
        dialog.open(parent.as_ref(), gio::Cancellable::NONE, move |result| {
            if let Some(path) = result.ok().and_then(|file| file.path()) {
                chosen(path);
            }
        });
    }

    /// The copy runs on GIO's blocking pool, so a slow file system never stalls the UI.
    fn import(
        &self,
        source: &Path,
        replace: bool,
        done: Box<dyn FnOnce(Result<Imported, ImportError>)>,
    ) {
        let (source, folder) = (source.to_path_buf(), self.folder());
        let copy =
            gio::spawn_blocking(move || crate::shader_library::import(&source, &folder, replace));
        glib::spawn_future_local(async move {
            done(copy.await.unwrap_or_else(|_| {
                Err(ImportError::Io(
                    "the import stopped unexpectedly".to_owned(),
                ))
            }));
        });
    }

    /// An `adw::AlertDialog`; its heading is plain text.
    fn confirm_replace(&self, anchor: &gtk4::Widget, name: &str, done: Box<dyn FnOnce(bool)>) {
        let dialog = adw::AlertDialog::new(
            Some(&format!("Replace “{}”?", display_safe(name))),
            Some("The shader library already has a shader with this name."),
        );
        dialog.add_responses(&[("cancel", "Cancel"), ("replace", "Replace")]);
        dialog.set_response_appearance("replace", adw::ResponseAppearance::Destructive);
        dialog.set_default_response(Some("cancel"));
        dialog.set_close_response("cancel");
        dialog.choose(anchor, gio::Cancellable::NONE, move |response| {
            done(response == "replace");
        });
    }

    /// `xdg-open` with the user's own `GDK_DEBUG`, for an absolute folder only.
    fn open_folder(&self) -> Result<(), String> {
        let folder = self.folder();
        let folder = crate::shader_library::openable_folder(&folder)?;
        crate::shader_library::ensure_dir(folder).map_err(|e| e.to_string())?;
        crate::launcher_env::xdg_open(folder.as_os_str())
            .map(|_| ())
            .map_err(|e| e.to_string())
    }
}

/// The applied profile's shader list; `None` when no profile of that name is applied.
type AppliedShaders = Rc<dyn Fn(&str) -> Option<Vec<ShaderPath>>>;

/// The "Shaders" group: expander, chain rows, Add Shader, Shader Library, Animation combo,
/// Reload Shaders. Edits go to the draft until Apply.
pub(super) fn build_shaders_group(
    profile: &tililix_core::Profile,
    current_name: &Rc<RefCell<String>>,
    draft: &Rc<DraftState>,
    status: ShaderStatus,
) -> adw::PreferencesGroup {
    build_group_with(
        profile,
        current_name,
        draft,
        status,
        applied_from_app(),
        Rc::new(DiskLibrary),
    )
}

/// The shader lists of the live app's config.
fn applied_from_app() -> AppliedShaders {
    Rc::new(|profile: &str| {
        let app = gio::Application::default().and_downcast::<crate::application::Application>()?;
        app.config()
            .profiles
            .get(profile)
            .map(|p| p.custom_shaders.clone())
    })
}

/// A flat icon button with a tooltip that doubles as its accessible label.
fn icon_button(icon: &str, label: &str) -> gtk4::Button {
    let button = gtk4::Button::from_icon_name(icon);
    button.add_css_class("flat");
    button.set_valign(gtk4::Align::Center);
    button.set_tooltip_text(Some(label));
    button.update_property(&[gtk4::accessible::Property::Label(label)]);
    button
}

/// A text button sized for a row's suffix.
fn row_text_button(label: &str) -> gtk4::Button {
    gtk4::Button::builder()
        .label(label)
        .valign(gtk4::Align::Center)
        .build()
}

/// [`build_shaders_group`] with its app-facing parts injected.
fn build_group_with(
    profile: &tililix_core::Profile,
    current_name: &Rc<RefCell<String>>,
    draft: &Rc<DraftState>,
    status: ShaderStatus,
    applied: AppliedShaders,
    library: ShaderLibrary,
) -> adw::PreferencesGroup {
    let group = adw::PreferencesGroup::builder().title("Shaders").build();
    let expander = adw::ExpanderRow::builder()
        .title("Custom Shaders")
        .expanded(false)
        // The subtitle names a file ("Failed: <file>"): text, never markup.
        .use_markup(false)
        .build();
    let reload = row_text_button("Reload Shaders");
    expander.add_suffix(&reload);

    // "Add Shader": a drop-down button listing the library names not in the chain. A
    // ComboRow cannot show "nothing selected", so an add action uses a menu button.
    let choices = gtk4::ListBox::builder()
        .selection_mode(gtk4::SelectionMode::None)
        .activate_on_single_click(true)
        .build();
    choices.add_css_class("navigation-sidebar");
    choices.set_placeholder(Some(
        &gtk4::Label::builder()
            .label("No shader to add")
            .margin_top(12)
            .margin_bottom(12)
            .margin_start(12)
            .margin_end(12)
            .build(),
    ));
    let scroller = gtk4::ScrolledWindow::builder()
        .hscrollbar_policy(gtk4::PolicyType::Never)
        .propagate_natural_height(true)
        .max_content_height(320)
        .child(&choices)
        .build();
    let popover = gtk4::Popover::builder().child(&scroller).build();
    popover.add_css_class("menu");
    let add_button = gtk4::MenuButton::builder()
        .icon_name("pan-down-symbolic")
        .popover(&popover)
        .valign(gtk4::Align::Center)
        .tooltip_text("Choose a Shader")
        .build();
    add_button.add_css_class("flat");
    add_button.update_property(&[gtk4::accessible::Property::Label("Choose a Shader")]);
    let add_row = adw::ActionRow::builder()
        .title("Add Shader")
        .use_markup(false)
        .build();
    add_row.add_suffix(&add_button);
    add_row.set_activatable_widget(Some(&add_button));
    expander.add_row(&add_row);

    // "Shader Library": the folder, Import… and Open Folder.
    let import = row_text_button("Import…");
    let open_folder = row_text_button("Open Folder");
    let library_row = adw::ActionRow::builder()
        .title("Shader Library")
        .use_markup(false)
        .build();
    library_row.add_suffix(&import);
    library_row.add_suffix(&open_folder);
    expander.add_row(&library_row);

    let rows = Rc::new(ShaderRows {
        expander: expander.downgrade(),
        add_row: add_row.downgrade(),
        add_button: add_button.downgrade(),
        choices: choices.downgrade(),
        library_row: library_row.downgrade(),
        reload: reload.downgrade(),
        shown: RefCell::default(),
        library_names: RefCell::new(library.names()),
        offered: RefCell::default(),
        library_note: RefCell::default(),
        current_name: Rc::clone(current_name),
        draft: Rc::clone(draft),
        status: Rc::clone(&status),
        applied,
        library: Rc::clone(&library),
        edit: profile_editor(current_name, draft),
    });

    {
        let rows = Rc::clone(&rows);
        reload.connect_clicked(move |_| {
            if !rows.draft.dirty.get() {
                rows.status.reload(&rows.current_name.borrow());
            }
        });
    }
    {
        // Each opening reads the folder again, so a file just dropped there shows at once.
        let rows = Rc::downgrade(&rows);
        popover.connect_show(move |_| {
            if let Some(rows) = rows.upgrade() {
                rows.reread_add_list();
            }
        });
    }
    {
        let rows = Rc::downgrade(&rows);
        let popover = popover.downgrade();
        choices.connect_row_activated(move |_, row| {
            let Some(rows) = rows.upgrade() else {
                return;
            };
            let chosen = usize::try_from(row.index())
                .ok()
                .and_then(|at| rows.offered.borrow().get(at).cloned());
            if let Some(popover) = popover.upgrade() {
                popover.popdown();
            }
            if let Some(name) = chosen {
                rows.add_name(&name);
            }
        });
    }
    {
        let rows = Rc::downgrade(&rows);
        import.connect_clicked(move |button| {
            if let Some(rows) = rows.upgrade() {
                let anchor = button.clone().upcast::<gtk4::Widget>();
                let weak = Rc::downgrade(&rows);
                let picked_over = anchor.clone();
                rows.library.pick_import(
                    &anchor,
                    Box::new(move |path| {
                        if let Some(rows) = weak.upgrade() {
                            rows.import(&picked_over, path, false);
                        }
                    }),
                );
            }
        });
    }
    {
        let rows = Rc::downgrade(&rows);
        open_folder.connect_clicked(move |_| {
            if let Some(rows) = rows.upgrade() {
                let note = rows
                    .library
                    .open_folder()
                    .err()
                    .map(|e| format!("Could not open the folder: {e}"));
                if let Some(note) = &note {
                    log::warn!("{note}");
                }
                *rows.library_note.borrow_mut() = note;
                rows.refresh();
            }
        });
    }

    let animation = adw::ComboRow::builder()
        .title("Animation")
        .model(&gtk4::StringList::new(&ANIMATION_LABELS))
        .selected(animation_index(profile.custom_shader_animation))
        .use_markup(false)
        .build();
    {
        let edit = Rc::clone(&rows.edit);
        animation.connect_selected_notify(move |row| {
            let mode = animation_at(row.selected());
            edit(&|p| p.custom_shader_animation = mode);
        });
    }

    // Statuses: the watch lives as long as the group's handlers do.
    let watch = {
        let rows = Rc::downgrade(&rows);
        status.watch(Box::new(move |changed: &str| {
            if let Some(rows) = rows.upgrade() {
                if *rows.current_name.borrow() == changed {
                    rows.refresh();
                }
            }
        }))
    };
    let watch = RefCell::new(Some(watch));
    group.connect_destroy(move |_| {
        watch.take();
    });

    // Apply buttons register after the page is built: follow them once shown.
    {
        let rows = Rc::clone(&rows);
        let followed: RefCell<Vec<glib::WeakRef<gtk4::Button>>> = RefCell::default();
        group.connect_map(move |_| {
            for button in rows.draft.apply_buttons() {
                let known = followed
                    .borrow()
                    .iter()
                    .any(|weak| weak.upgrade().as_ref() == Some(&button));
                if !known {
                    let rows = Rc::downgrade(&rows);
                    button.connect_sensitive_notify(move |_| {
                        if let Some(rows) = rows.upgrade() {
                            rows.refresh();
                        }
                    });
                    followed.borrow_mut().push(button.downgrade());
                }
            }
            rows.refresh();
        });
    }

    group.add(&expander);
    group.add(&animation);
    rows.refresh();
    group
}

/// The group's live part: rebuilds the chain rows and the Add list from the draft, the
/// applied list, the statuses and the library. Holds widgets weakly, so the group owns it
/// and not the other way round.
struct ShaderRows {
    expander: glib::WeakRef<adw::ExpanderRow>,
    add_row: glib::WeakRef<adw::ActionRow>,
    add_button: glib::WeakRef<gtk4::MenuButton>,
    choices: glib::WeakRef<gtk4::ListBox>,
    library_row: glib::WeakRef<adw::ActionRow>,
    reload: glib::WeakRef<gtk4::Button>,
    /// The chain rows now in the expander.
    shown: RefCell<Vec<gtk4::Widget>>,
    /// The library as last read: when the group was built, when the Add list opens and after
    /// an import.
    library_names: RefCell<Vec<String>>,
    /// The names the Add list shows, in row order.
    offered: RefCell<Vec<String>>,
    /// Why the last import or "Open Folder" failed; shown instead of the folder.
    library_note: RefCell<Option<String>>,
    current_name: Rc<RefCell<String>>,
    draft: Rc<DraftState>,
    status: ShaderStatus,
    applied: AppliedShaders,
    library: ShaderLibrary,
    edit: ProfileEdit,
}

impl ShaderRows {
    /// The draft profile's list.
    fn entries(&self) -> Vec<ShaderPath> {
        self.draft
            .config
            .borrow()
            .profiles
            .get(self.current_name.borrow().as_str())
            .map(|p| p.custom_shaders.clone())
            .unwrap_or_default()
    }

    /// Edits the draft list (enabling Apply), then shows it.
    fn change(self: &Rc<Self>, change: impl Fn(&mut Vec<ShaderPath>)) {
        (self.edit)(&|p| change(&mut p.custom_shaders));
        self.refresh();
    }

    /// Appends the library shader `name` to the draft chain. Only a real addition edits the
    /// draft (and enables Apply); a name already in the chain or a full chain changes nothing.
    fn add_name(self: &Rc<Self>, name: &str) -> AddOutcome {
        let mut list = self.entries();
        let outcome = push_library_name(&mut list, name);
        if outcome == AddOutcome::Added {
            self.change(move |entries| entries.clone_from(&list));
        }
        outcome
    }

    /// Reads the library folder again and refills the Add list only: the open popover's row
    /// stays where it is.
    fn reread_add_list(&self) {
        *self.library_names.borrow_mut() = self.library.names();
        if let Some(add_row) = self.add_row.upgrade() {
            self.refresh_add_list(&add_row, &self.entries());
        }
    }

    /// Copies `path` into the library and appends it to the draft chain (once); an existing
    /// name is replaced only once the user agrees.
    fn import(self: &Rc<Self>, anchor: &gtk4::Widget, path: PathBuf, replace: bool) {
        let rows = Rc::downgrade(self);
        let anchor = anchor.clone();
        let source = path.clone();
        self.library.import(
            &source,
            replace,
            Box::new(move |result| {
                let Some(rows) = rows.upgrade() else {
                    return;
                };
                match result {
                    Ok(Imported::Copied(name) | Imported::AlreadyThere(name)) => {
                        *rows.library_names.borrow_mut() = rows.library.names();
                        // Into the chain as an unapplied draft, once.
                        let full = rows.add_name(&name) == AddOutcome::Full;
                        *rows.library_note.borrow_mut() = full.then(|| {
                            format!(
                                "Imported {name}; not added: the chain already holds \
                                 {MAX_SHADERS} shaders"
                            )
                        });
                        rows.refresh();
                    }
                    Err(ImportError::Exists(name)) if !replace => {
                        let weak = Rc::downgrade(&rows);
                        let again = anchor.clone();
                        rows.library.confirm_replace(
                            &anchor,
                            &name,
                            Box::new(move |yes| {
                                if let Some(rows) = weak.upgrade().filter(|_| yes) {
                                    rows.import(&again, path, true);
                                }
                            }),
                        );
                    }
                    Err(error) => {
                        let note = format!("Import failed: {error}");
                        log::warn!("{note}");
                        *rows.library_note.borrow_mut() = Some(note);
                        rows.refresh();
                    }
                }
            }),
        );
    }

    /// Rebuilds the chain rows, the Add list, the subtitles and the buttons' sensitivity.
    fn refresh(self: &Rc<Self>) {
        let (Some(expander), Some(add_row), Some(library_row), Some(reload)) = (
            self.expander.upgrade(),
            self.add_row.upgrade(),
            self.library_row.upgrade(),
            self.reload.upgrade(),
        ) else {
            return;
        };
        for row in self.shown.take() {
            expander.remove(&row);
        }
        expander.remove(&add_row);
        expander.remove(&library_row);
        let name = self.current_name.borrow().clone();
        let entries = self.entries();
        let applied = (self.applied)(&name);
        let states = row_states(&entries, applied.as_deref(), &self.status.files(&name));
        expander.set_subtitle(&expander_subtitle(&entries, &states));
        for (index, (entry, state)) in entries.iter().zip(&states).enumerate() {
            let row = self.file_row(index, entries.len(), entry, state);
            expander.add_row(&row);
            self.shown.borrow_mut().push(row.upcast());
        }
        expander.add_row(&add_row);
        expander.add_row(&library_row);
        self.refresh_add_list(&add_row, &entries);
        let note = self.library_note.borrow().clone();
        library_row.set_subtitle(&note.map_or_else(
            || folder_label(&self.library.folder(), Some(glib::home_dir().as_path())),
            |note| display_safe(&note),
        ));
        reload.set_sensitive(!self.draft.dirty.get());
    }

    /// Fills the Add list with the names not in `entries` and says why it is empty.
    fn refresh_add_list(&self, add_row: &adw::ActionRow, entries: &[ShaderPath]) {
        let (Some(choices), Some(button)) = (self.choices.upgrade(), self.add_button.upgrade())
        else {
            return;
        };
        choices.remove_all();
        let library = self.library_names.borrow();
        let offered = available_names(&library, entries);
        for name in &offered {
            let label = gtk4::Label::builder()
                .label(display_safe(name))
                .use_markup(false)
                .xalign(0.0)
                .build();
            choices.append(&gtk4::ListBoxRow::builder().child(&label).build());
        }
        let full = entries.len() >= MAX_SHADERS;
        add_row.set_subtitle(if full {
            "The chain holds 16 shaders, the most it can"
        } else if library.is_empty() {
            "The library is empty: import a shader or open its folder"
        } else if offered.is_empty() {
            "Every library shader is in the chain"
        } else {
            "Choose from the shader library"
        });
        // Openable while the list is empty: opening it reads the folder again.
        button.set_sensitive(!full);
        add_row.set_activatable(!full);
        drop(library);
        *self.offered.borrow_mut() = offered;
    }

    /// One chain row: name, entry or status, status icon, move and remove buttons.
    fn file_row(
        self: &Rc<Self>,
        index: usize,
        count: usize,
        entry: &ShaderPath,
        state: &RowState,
    ) -> adw::ActionRow {
        let text = row_text(entry, state);
        let row = adw::ActionRow::builder()
            .title(file_title(entry))
            .subtitle(text.subtitle.as_str())
            .use_markup(false)
            .build();
        row.set_tooltip_text(text.tooltip.as_deref());
        if let Some((icon, label)) = text.icon {
            let image = gtk4::Image::from_icon_name(icon);
            image.set_tooltip_text(Some(label));
            image.update_property(&[gtk4::accessible::Property::Label(label)]);
            row.add_suffix(&image);
        }
        row.add_suffix(
            &self.row_button("go-up-symbolic", "Move Up", index > 0, move |list| {
                if index > 0 && index < list.len() {
                    list.swap(index - 1, index);
                }
            }),
        );
        row.add_suffix(&self.row_button(
            "go-down-symbolic",
            "Move Down",
            index + 1 < count,
            move |list| {
                if index + 1 < list.len() {
                    list.swap(index, index + 1);
                }
            },
        ));
        row.add_suffix(
            &self.row_button("list-remove-symbolic", "Remove", true, move |list| {
                if index < list.len() {
                    list.remove(index);
                }
            }),
        );
        row
    }

    /// A flat icon button of a chain row that applies `change` to the draft list.
    fn row_button(
        self: &Rc<Self>,
        icon: &str,
        label: &str,
        sensitive: bool,
        change: impl Fn(&mut Vec<ShaderPath>) + 'static,
    ) -> gtk4::Button {
        let button = icon_button(icon, label);
        button.set_sensitive(sensitive);
        let rows = Rc::downgrade(self);
        button.connect_clicked(move |_| {
            if let Some(rows) = rows.upgrade() {
                rows.change(&change);
            }
        });
        button
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A shader entry the tests know to be valid.
    fn entry(text: &str) -> ShaderPath {
        ShaderPath::parse(text).expect("a valid entry")
    }

    #[test]
    fn the_add_list_offers_library_names_not_in_the_chain() {
        let library: Vec<String> = ["Aurora", "CRT", "crt", "vhs", "x.glsl"]
            .map(String::from)
            .to_vec();
        let chain = [
            entry("?crt.glsl"),
            entry("~/s/vhs.glsl"),
            entry("x.glsl.glsl"),
            entry("missing"),
        ];
        assert_eq!(
            available_names(&library, &chain),
            ["Aurora", "CRT", "vhs"],
            "`crt.glsl` is `crt`; a path entry does not hide a name; case matters"
        );
        assert_eq!(
            available_names(&library, &[entry("x.glsl")]),
            ["Aurora", "CRT", "crt", "vhs", "x.glsl"],
            "the entry `x.glsl` is the shader `x`, not `x.glsl`"
        );
        assert_eq!(available_names(&library, &[]), library);
        assert!(available_names(&[], &chain).is_empty(), "empty by default");
    }

    #[test]
    fn adding_a_library_name_stores_an_entry_that_names_it_back() {
        use AddOutcome::{Added, Full, InChain};
        let mut list = vec![entry("crt")];
        assert_eq!(push_library_name(&mut list, "vhs"), Added);
        assert_eq!(push_library_name(&mut list, "x.glsl"), Added);
        assert_eq!(list, [entry("crt"), entry("vhs"), entry("x.glsl.glsl")]);
        assert_eq!(list[2].library_name(), Some("x.glsl"));
        assert_eq!(push_library_name(&mut list, "vhs"), InChain);
        let mut written = vec![entry("?crt.glsl")];
        assert_eq!(
            push_library_name(&mut written, "crt"),
            InChain,
            "`?crt.glsl` is `crt`"
        );
        assert_eq!(written, [entry("?crt.glsl")]);
        let mut full: Vec<ShaderPath> = (0..MAX_SHADERS).map(|i| entry(&format!("s{i}"))).collect();
        assert_eq!(push_library_name(&mut full, "vhs"), Full, "16 at most");
        assert_eq!(
            push_library_name(&mut full, "s3"),
            InChain,
            "in the chain first"
        );
        assert_eq!(full.len(), MAX_SHADERS);
    }

    #[test]
    fn the_library_folder_is_shown_under_home() {
        let home = Path::new("/h/ann");
        assert_eq!(
            folder_label(Path::new("/h/ann/.config/tililix/shaders"), Some(home)),
            "~/.config/tililix/shaders"
        );
        assert_eq!(
            folder_label(Path::new("/h/annex/shaders"), Some(home)),
            "/h/annex/shaders"
        );
        assert_eq!(
            folder_label(Path::new("/cfg/shaders"), None),
            "/cfg/shaders"
        );
        assert_eq!(
            folder_label(Path::new("/h/ann/ev\u{202E}il\u{7}/shaders"), Some(home)),
            "~/evil/shaders",
            "no control or bidi characters"
        );
    }

    #[test]
    fn row_states_follow_the_applied_list() {
        use FileStatus::{Pending, Ready, Skipped};
        use RowState::{NotApplied, Status, Unknown};
        let (a, b, c) = (entry("a.glsl"), entry("?b.glsl"), entry("c.glsl"));
        let failed = FileStatus::Failed {
            first: "b.glsl:3: error".into(),
            more: vec![],
        };
        let statuses = [Ready, failed.clone()];
        assert_eq!(
            row_states(
                &[b.clone(), c.clone(), a.clone()],
                Some(&[a.clone(), b.clone()][..]),
                &statuses
            ),
            [Status(failed.clone()), NotApplied, Status(Ready)],
            "reordered rows keep their status; a new one is not applied"
        );
        assert_eq!(
            row_states(
                &[a.clone(), a.clone()],
                Some(&[a.clone(), b.clone(), a.clone()][..]),
                &[Ready, Pending, Skipped]
            ),
            [Status(Ready), Status(Skipped)],
            "duplicates pair up in order"
        );
        assert_eq!(
            row_states(
                std::slice::from_ref(&a),
                Some(std::slice::from_ref(&a)),
                &[]
            ),
            [Unknown],
            "no status from the app"
        );
        assert_eq!(
            row_states(std::slice::from_ref(&a), None, &statuses),
            [NotApplied],
            "the profile is not applied yet"
        );
        assert_eq!(
            row_states(&[entry("b.glsl")], Some(&[b][..]), &statuses),
            [NotApplied],
            "dropping the ? is an edit"
        );
    }

    #[test]
    fn the_expander_subtitle_counts_or_names_the_failure() {
        let failed = FileStatus::Failed {
            first: "crt.glsl:1: error".into(),
            more: vec![],
        };
        assert_eq!(expander_subtitle(&[], &[]), "None");
        assert_eq!(
            expander_subtitle(&[entry("a.glsl")], &[RowState::Unknown]),
            "1 shader"
        );
        assert_eq!(
            expander_subtitle(
                &[entry("a.glsl"), entry("b.glsl")],
                &[RowState::NotApplied, RowState::Unknown]
            ),
            "2 shaders"
        );
        assert_eq!(
            expander_subtitle(
                &[entry("a.glsl"), entry("~/s/crt.glsl")],
                &[
                    RowState::Status(FileStatus::Ready),
                    RowState::Status(failed)
                ]
            ),
            "Failed: ~/s/crt.glsl"
        );
        assert_eq!(file_title(&entry("~")), "~", "a path as written");
        assert_eq!(
            file_title(&entry("?crt.glsl")),
            "crt",
            "a name: just the name"
        );
        assert_eq!(file_title(&entry("?/s/crt.glsl")), "?/s/crt.glsl");
    }

    #[test]
    fn row_text_shows_the_status_and_never_the_name() {
        let b = entry("?~/s/b.glsl");
        let subtitle = |state: RowState| row_text(&b, &state).subtitle;
        assert_eq!(subtitle(RowState::Unknown), "");
        assert_eq!(subtitle(RowState::NotApplied), "Not applied yet");
        assert_eq!(
            subtitle(RowState::Status(FileStatus::Pending)),
            "Compiling…"
        );
        assert_eq!(subtitle(RowState::Status(FileStatus::Ready)), "Ready");
        assert_eq!(
            subtitle(RowState::Status(FileStatus::Skipped)),
            "Skipped: file not found"
        );
        for state in [
            RowState::Unknown,
            RowState::NotApplied,
            RowState::Status(FileStatus::Ready),
        ] {
            assert_eq!(
                row_text(&b, &state).tooltip.as_deref(),
                Some("?~/s/b.glsl"),
                "the entry as written, in the tooltip only"
            );
        }
        let crt = entry("crt");
        for state in [
            RowState::Unknown,
            RowState::NotApplied,
            RowState::Status(FileStatus::Pending),
            RowState::Status(FileStatus::Ready),
        ] {
            assert!(
                !row_text(&crt, &state).subtitle.contains("crt"),
                "{state:?}"
            );
        }
        let status = |s| row_text(&b, &RowState::Status(s)).icon;
        assert_eq!(
            status(FileStatus::Pending),
            Some(("content-loading-symbolic", "Compiling"))
        );
        assert_eq!(
            status(FileStatus::Ready),
            Some(("object-select-symbolic", "Ready"))
        );
        assert_eq!(
            status(FileStatus::Skipped),
            Some(("action-unavailable-symbolic", "Skipped: file not found"))
        );
        assert_eq!(row_text(&b, &RowState::NotApplied).icon, None);
        let failed = FileStatus::Failed {
            first: "b.glsl:12: error: x".into(),
            more: (13..20).map(|l| format!("b.glsl:{l}: error")).collect(),
        };
        let text = row_text(&b, &RowState::Status(failed));
        assert_eq!(text.subtitle, "b.glsl:12: error: x");
        assert_eq!(
            text.tooltip.as_deref(),
            Some(
                "?~/s/b.glsl\nb.glsl:13: error\nb.glsl:14: error\nb.glsl:15: error\nb.glsl:16: error"
            ),
            "the entry, then the next few lines"
        );
        assert_eq!(text.icon, Some(("dialog-error-symbolic", "Failed")));
    }

    /// Adversary: an entry whose file name carries a bidi override, a C0 byte and an escape
    /// sequence is shown without them in titles, subtitles and tooltips.
    #[test]
    fn hostile_entries_are_shown_without_controls_or_bidi_overrides() {
        let clean = |text: &str| !text.chars().any(|c| c.is_control() || c == '\u{202E}');
        let hostile = entry("~/s/ev\u{202E}il\u{7}\u{1b}[2J.glsl");
        assert_eq!(file_title(&hostile), "~/s/evil[2J.glsl");
        let failed = RowState::Status(FileStatus::Failed {
            first: "x".into(),
            more: vec![],
        });
        for state in [RowState::NotApplied, RowState::Unknown, failed.clone()] {
            let text = row_text(&hostile, &state);
            assert!(clean(&text.subtitle), "{:?}", text.subtitle);
            let tooltip = text.tooltip.unwrap_or_default();
            assert!(tooltip.lines().all(clean), "{tooltip:?}");
        }
        let subtitle = expander_subtitle(std::slice::from_ref(&hostile), &[failed]);
        assert_eq!(subtitle, "Failed: ~/s/evil[2J.glsl");
    }

    #[test]
    fn animation_entries_follow_the_setting() {
        assert_eq!(ANIMATION_LABELS, ["Off", "When focused", "Always"]);
        for (index, mode) in [
            ShaderAnimation::Off,
            ShaderAnimation::Focused,
            ShaderAnimation::Always,
        ]
        .into_iter()
        .enumerate()
        {
            assert_eq!(animation_index(mode), index as u32);
            assert_eq!(animation_at(index as u32), mode);
        }
        assert_eq!(
            animation_at(7),
            ShaderAnimation::Focused,
            "out of range: the default"
        );
    }

    #[test]
    fn no_status_source_knows_nothing() {
        let status: ShaderStatus = Rc::new(NoShaderStatus);
        assert!(status.files("work").is_empty());
        status.reload("work");
        let _watch = status.watch(Box::new(|_| panic!("no source ever calls back")));
    }

    #[test]
    fn a_status_watch_runs_its_closure_once_on_drop() {
        let runs = Rc::new(std::cell::Cell::new(0));
        let watch = {
            let runs = Rc::clone(&runs);
            StatusWatch::new(move || runs.set(runs.get() + 1))
        };
        assert_eq!(runs.get(), 0, "not before the drop");
        drop(watch);
        assert_eq!(runs.get(), 1);
        drop(StatusWatch(None));
    }

    /// The fake's watchers; a dropped watch leaves `None` in its slot.
    type Watchers = Rc<RefCell<Vec<Option<Box<dyn Fn(&str)>>>>>;

    /// A status source the test drives.
    #[derive(Default)]
    struct FakeStatus {
        files: RefCell<Vec<FileStatus>>,
        reloads: RefCell<Vec<String>>,
        watchers: Watchers,
    }

    impl FakeStatus {
        /// Tells every live watcher that `profile`'s statuses moved.
        fn changed(&self, profile: &str) {
            for watcher in self.watchers.borrow().iter().flatten() {
                watcher(profile);
            }
        }
    }

    impl ShaderStatusSource for FakeStatus {
        /// Whatever the test last set, for any profile.
        fn files(&self, _profile: &str) -> Vec<FileStatus> {
            self.files.borrow().clone()
        }
        /// Records the reload.
        fn reload(&self, profile: &str) {
            self.reloads.borrow_mut().push(profile.to_owned());
        }
        /// Keeps `changed` until the watch drops.
        fn watch(&self, changed: Box<dyn Fn(&str)>) -> StatusWatch {
            let mut watchers = self.watchers.borrow_mut();
            watchers.push(Some(changed));
            let index = watchers.len() - 1;
            let watchers = Rc::downgrade(&self.watchers);
            StatusWatch::new(move || {
                if let Some(watchers) = watchers.upgrade() {
                    watchers.borrow_mut()[index] = None;
                }
            })
        }
    }

    /// Every widget under `root`, depth first.
    fn descendants(root: &gtk4::Widget) -> Vec<gtk4::Widget> {
        let mut all = vec![root.clone()];
        let mut child = root.first_child();
        while let Some(c) = child {
            all.extend(descendants(&c));
            child = c.next_sibling();
        }
        all
    }

    /// The first preferences row titled `title` under `root`.
    fn row_titled<T: IsA<gtk4::Widget>>(root: &impl IsA<gtk4::Widget>, title: &str) -> T {
        descendants(root.upcast_ref())
            .into_iter()
            .find(|w| {
                w.downcast_ref::<adw::PreferencesRow>()
                    .is_some_and(|row| row.title() == title)
            })
            .and_then(|w| w.downcast().ok())
            .unwrap_or_else(|| panic!("no row titled {title:?}"))
    }

    /// The first button under `root` with this label or tooltip.
    fn button_labelled(root: &impl IsA<gtk4::Widget>, label: &str) -> gtk4::Button {
        descendants(root.upcast_ref())
            .into_iter()
            .filter_map(|w| w.downcast::<gtk4::Button>().ok())
            .find(|b| {
                b.label().as_deref() == Some(label) || b.tooltip_text().as_deref() == Some(label)
            })
            .unwrap_or_else(|| panic!("no button {label:?}"))
    }

    /// The text every label under `root` shows, markup already applied.
    fn shown_texts(root: &impl IsA<gtk4::Widget>) -> Vec<String> {
        descendants(root.upcast_ref())
            .into_iter()
            .filter_map(|w| w.downcast::<gtk4::Label>().ok())
            .map(|label| label.text().to_string())
            .collect()
    }

    /// Whether `root` holds a status icon labelled `label`.
    fn has_icon(root: &impl IsA<gtk4::Widget>, label: &str) -> bool {
        descendants(root.upcast_ref())
            .iter()
            .any(|w| w.is::<gtk4::Image>() && w.tooltip_text().as_deref() == Some(label))
    }

    /// Runs the default main context for about `ms` milliseconds.
    fn pump(ms: u64) {
        let ctx = glib::MainContext::default();
        let end = std::time::Instant::now() + std::time::Duration::from_millis(ms);
        while std::time::Instant::now() < end {
            ctx.iteration(false);
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
    }

    /// A library the test drives: names, a scripted import answer, recorded calls.
    #[derive(Default)]
    struct FakeLibrary {
        names: RefCell<Vec<String>>,
        listings: std::cell::Cell<usize>,
        /// Answers of `import`, front first; then `Copied` of the file stem.
        answers: RefCell<std::collections::VecDeque<Result<Imported, ImportError>>>,
        imports: RefCell<Vec<(PathBuf, bool)>>,
        asked: RefCell<Vec<String>>,
        agree: std::cell::Cell<bool>,
        opened: std::cell::Cell<usize>,
        open_error: RefCell<Option<String>>,
    }

    impl ShaderLibrarySource for FakeLibrary {
        /// The scripted names, counting reads.
        fn names(&self) -> Vec<String> {
            self.listings.set(self.listings.get() + 1);
            self.names.borrow().clone()
        }
        /// A fixed folder under a fake home.
        fn folder(&self) -> PathBuf {
            glib::home_dir().join(".config/tililix/shaders")
        }
        /// Always picks `/src/new.glsl`.
        fn pick_import(&self, _anchor: &gtk4::Widget, chosen: Box<dyn FnOnce(PathBuf)>) {
            chosen(PathBuf::from("/src/new.glsl"));
        }
        /// Records, answers at once; a copy adds its name to the library.
        fn import(
            &self,
            source: &Path,
            replace: bool,
            done: Box<dyn FnOnce(Result<Imported, ImportError>)>,
        ) {
            self.imports
                .borrow_mut()
                .push((source.to_path_buf(), replace));
            let answer = self.answers.borrow_mut().pop_front().unwrap_or_else(|| {
                Ok(Imported::Copied(
                    source
                        .file_stem()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .into(),
                ))
            });
            if let Ok(Imported::Copied(name)) = &answer {
                self.names.borrow_mut().push(name.clone());
            }
            done(answer);
        }
        /// Records the name and gives the scripted answer.
        fn confirm_replace(&self, _anchor: &gtk4::Widget, name: &str, done: Box<dyn FnOnce(bool)>) {
            self.asked.borrow_mut().push(name.to_owned());
            done(self.agree.get());
        }
        /// Counts; fails when told to.
        fn open_folder(&self) -> Result<(), String> {
            self.opened.set(self.opened.get() + 1);
            self.open_error.borrow().clone().map_or(Ok(()), Err)
        }
    }

    /// The Add list: the list box inside the Add Shader popover.
    fn add_list(root: &impl IsA<gtk4::Widget>) -> gtk4::ListBox {
        descendants(root.upcast_ref())
            .into_iter()
            .filter(|w| w.ancestor(gtk4::Popover::static_type()).is_some())
            .find_map(|w| w.downcast::<gtk4::ListBox>().ok())
            .expect("the Add list")
    }

    /// Pops the Add Shader list up, as a click on its button does.
    fn open_add_list(root: &impl IsA<gtk4::Widget>) {
        add_menu_button(root).popup();
        pump(50);
    }

    /// Pops the Add Shader list down.
    fn close_add_list(root: &impl IsA<gtk4::Widget>) {
        add_menu_button(root).popdown();
        pump(50);
    }

    /// The Add Shader drop-down button.
    fn add_menu_button(root: &impl IsA<gtk4::Widget>) -> gtk4::MenuButton {
        descendants(root.upcast_ref())
            .into_iter()
            .find_map(|w| w.downcast::<gtk4::MenuButton>().ok())
            .expect("the Add button")
    }

    /// The labels of the Add list's rows, in order (the empty-list placeholder excluded).
    fn add_choices(root: &impl IsA<gtk4::Widget>) -> Vec<String> {
        let list = add_list(root);
        descendants(list.upcast_ref())
            .into_iter()
            .filter(|w| w.ancestor(gtk4::ListBoxRow::static_type()).is_some())
            .filter_map(|w| w.downcast::<gtk4::Label>().ok())
            .map(|label| label.text().to_string())
            .collect()
    }

    /// Activates the Add list's row showing `name`.
    fn choose(root: &impl IsA<gtk4::Widget>, name: &str) {
        let list = add_list(root);
        let at = add_choices(root)
            .iter()
            .position(|label| label == name)
            .unwrap_or_else(|| panic!("{name:?} not offered"));
        let row = list
            .row_at_index(i32::try_from(at).expect("small"))
            .expect("a row");
        list.emit_by_name::<()>("row-activated", &[&row]);
    }

    /// The group lists the chain with its statuses, follows status changes,
    /// reloads only without pending edits, re-reads the library when the Add list opens, adds
    /// library names from its list, imports (asking before replacing),
    /// opens the folder, edits the draft (reorder, remove, animation) and
    /// Apply writes the TOML. Names, entries and errors are shown as text,
    /// never markup.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh shader_editor_group"]
    fn shader_editor_group() {
        crate::test_display::init_test_display();
        libadwaita::init().expect("adw init");
        // The app saves under XDG_CONFIG_HOME: keep it off the developer's file.
        let home =
            std::env::temp_dir().join(format!("tililix-prefs-shaders-{}", std::process::id()));
        std::fs::create_dir_all(&home).expect("scratch config home");
        std::env::set_var("XDG_CONFIG_HOME", &home);
        let config_file = crate::config_watcher::config_path();
        assert!(config_file.starts_with(&home));

        let mut config = tililix_core::Config::default();
        let work = tililix_core::Profile {
            custom_shaders: vec![entry("crt"), entry("?~/<b>b.glsl")],
            ..Default::default()
        };
        config
            .add_profile("work".to_string(), work)
            .expect("a fresh name");
        let app = crate::application::Application::default();
        let _ = app.seed_workspace();
        app.set_config_for_test(config);
        let _app_window = crate::window::Window::new_empty(&app);

        let draft = super::super::DraftState::new(app.config());
        let apply = gtk4::Button::with_label("Apply");
        draft.register_apply_button(&apply);
        let status = Rc::new(FakeStatus::default());
        *status.files.borrow_mut() = vec![FileStatus::Pending, FileStatus::Pending];
        let applied: AppliedShaders = {
            let app = app.clone();
            Rc::new(move |name: &str| {
                app.config()
                    .profiles
                    .get(name)
                    .map(|p| p.custom_shaders.clone())
            })
        };
        let library = Rc::new(FakeLibrary::default());
        *library.names.borrow_mut() = ["<i>x", "CRT", "crt", "vhs"].map(String::from).to_vec();
        let name = Rc::new(RefCell::new("work".to_string()));
        let profile = draft.config.borrow().profiles["work"].clone();
        let group = build_group_with(
            &profile,
            &name,
            &draft,
            status.clone(),
            applied,
            library.clone(),
        );
        let window = gtk4::Window::new();
        window.set_child(Some(&group));
        window.present();
        pump(100);
        assert!(!draft.dirty.get(), "building the group edits nothing");
        assert_eq!(library.listings.get(), 1, "the library is read on open");

        let expander = row_titled::<adw::ExpanderRow>(&group, "Custom Shaders");
        assert!(!expander.is_expanded(), "collapsed");
        assert_eq!(expander.property::<String>("subtitle"), "2 shaders");
        let crt = row_titled::<adw::ActionRow>(&group, "crt");
        assert_eq!(
            crt.subtitle().as_deref(),
            Some("Compiling…"),
            "the status, never the name again"
        );
        let markup = row_titled::<adw::ActionRow>(&group, "?~/<b>b.glsl");
        assert!(
            !markup.property::<bool>("use-markup"),
            "a file name is text, never markup"
        );
        assert_eq!(markup.subtitle().as_deref(), Some("Compiling…"));
        assert_eq!(markup.tooltip_text().as_deref(), Some("?~/<b>b.glsl"));
        assert!(has_icon(&markup, "Compiling"));
        let library_row = row_titled::<adw::ActionRow>(&group, "Shader Library");
        assert_eq!(
            library_row.subtitle().as_deref(),
            Some("~/.config/tililix/shaders")
        );

        // The Add list offers the library names not in the chain, as text.
        assert_eq!(add_choices(&group), ["<i>x", "CRT", "vhs"]);
        let add = row_titled::<adw::ActionRow>(&group, "Add Shader");
        assert_eq!(
            add.subtitle().as_deref(),
            Some("Choose from the shader library")
        );

        *status.files.borrow_mut() = vec![
            FileStatus::Ready,
            FileStatus::Failed {
                first: "b.glsl:12: error: x".into(),
                more: vec!["b.glsl:13: error: y".into()],
            },
        ];
        status.changed("work");
        assert_eq!(
            expander.property::<String>("subtitle"),
            "Failed: ?~/<b>b.glsl"
        );
        let failed = row_titled::<adw::ActionRow>(&group, "?~/<b>b.glsl");
        assert_eq!(failed.subtitle().as_deref(), Some("b.glsl:12: error: x"));
        assert_eq!(
            failed.tooltip_text().as_deref(),
            Some("?~/<b>b.glsl\nb.glsl:13: error: y")
        );
        assert!(has_icon(
            &row_titled::<adw::ActionRow>(&group, "crt"),
            "Ready"
        ));
        assert_eq!(
            row_titled::<adw::ActionRow>(&group, "crt")
                .subtitle()
                .as_deref(),
            Some("Ready")
        );

        // Reload: a new generation only.
        library.names.borrow_mut().push("bloom".into());
        let reload = button_labelled(&group, "Reload Shaders");
        assert!(reload.is_sensitive(), "nothing pending");
        reload.emit_clicked();
        assert_eq!(*status.reloads.borrow(), ["work"]);
        assert_eq!(library.listings.get(), 1, "Reload does not list the folder");
        // Opening the Add list reads the folder again: a new file shows at once.
        open_add_list(&group);
        assert_eq!(library.listings.get(), 2);
        assert_eq!(add_choices(&group), ["<i>x", "CRT", "vhs", "bloom"]);
        close_add_list(&group);

        // Importing a shader the applied chain already holds is no edit: Apply stays off.
        library
            .answers
            .borrow_mut()
            .push_back(Ok(Imported::AlreadyThere("crt".into())));
        button_labelled(&group, "Import…").emit_clicked();
        assert!(!draft.dirty.get(), "a no-op import leaves the draft clean");
        assert!(reload.is_sensitive(), "and Reload Shaders usable");
        assert_eq!(entries_of(&draft, "work").len(), 2);
        library.imports.borrow_mut().clear();

        // Adding a name drafts it and takes it off the list.
        choose(&group, "vhs");
        assert!(draft.dirty.get(), "an edit enables Apply");
        assert!(!reload.is_sensitive(), "insensitive with unapplied edits");
        let added = row_titled::<adw::ActionRow>(&group, "vhs");
        assert_eq!(added.subtitle().as_deref(), Some("Not applied yet"));
        assert_eq!(add_choices(&group), ["<i>x", "CRT", "bloom"]);

        // Import: an existing name asks first; agreeing replaces it.
        library
            .answers
            .borrow_mut()
            .push_back(Err(ImportError::Exists("new".into())));
        library.agree.set(true);
        button_labelled(&group, "Import…").emit_clicked();
        assert_eq!(*library.asked.borrow(), ["new"]);
        assert_eq!(
            *library.imports.borrow(),
            [
                (PathBuf::from("/src/new.glsl"), false),
                (PathBuf::from("/src/new.glsl"), true)
            ]
        );
        assert_eq!(
            entries_of(&draft, "work").last(),
            Some(&entry("new")),
            "an import joins the chain as a draft"
        );
        assert!(
            !add_choices(&group).contains(&"new".to_owned()),
            "in the chain: not offered"
        );
        assert_eq!(
            row_titled::<adw::ActionRow>(&group, "new")
                .subtitle()
                .as_deref(),
            Some("Not applied yet")
        );
        // Declining replaces nothing.
        library
            .answers
            .borrow_mut()
            .push_back(Err(ImportError::Exists("new".into())));
        library.agree.set(false);
        button_labelled(&group, "Import…").emit_clicked();
        assert_eq!(library.imports.borrow().len(), 3, "no second try");
        // Importing it again (the same file) does not add it twice.
        button_labelled(&group, "Import…").emit_clicked();
        assert_eq!(
            entries_of(&draft, "work")
                .iter()
                .filter(|e| e.library_name() == Some("new"))
                .count(),
            1,
            "never twice in the chain"
        );
        button_labelled(&row_titled::<adw::ActionRow>(&group, "new"), "Remove").emit_clicked();
        // A refused file says why, as text, where the folder was.
        library
            .answers
            .borrow_mut()
            .push_back(Err(ImportError::Load(
                crate::shader_loader::LoadError::NotRegular("device"),
            )));
        button_labelled(&group, "Import…").emit_clicked();
        assert_eq!(
            library_row.subtitle().as_deref(),
            Some("Import failed: not a regular file (device)")
        );

        // Open Folder.
        button_labelled(&group, "Open Folder").emit_clicked();
        assert_eq!(library.opened.get(), 1);
        assert_eq!(
            library_row.subtitle().as_deref(),
            Some("~/.config/tililix/shaders"),
            "success clears the note"
        );
        *library.open_error.borrow_mut() = Some("no xdg-open".into());
        button_labelled(&group, "Open Folder").emit_clicked();
        assert_eq!(
            library_row.subtitle().as_deref(),
            Some("Could not open the folder: no xdg-open")
        );

        let added = row_titled::<adw::ActionRow>(&group, "vhs");
        button_labelled(&added, "Move Up").emit_clicked();
        button_labelled(&row_titled::<adw::ActionRow>(&group, "crt"), "Remove").emit_clicked();
        assert!(
            add_choices(&group).contains(&"crt".to_owned()),
            "removed: offered again"
        );
        row_titled::<adw::ComboRow>(&group, "Animation").set_selected(2);
        let stored = draft.config.borrow().profiles["work"].clone();
        assert_eq!(stored.custom_shaders, [entry("vhs"), entry("?~/<b>b.glsl")]);
        assert_eq!(stored.custom_shader_animation, ShaderAnimation::Always);

        draft.commit(&app);
        // The write is debounced by 500 ms.
        pump(800);
        let saved: toml::Table = std::fs::read_to_string(&config_file)
            .expect("config written")
            .parse()
            .expect("valid TOML");
        let work = saved["profiles"]["work"].as_table().expect("work");
        assert_eq!(
            work["custom_shaders"],
            toml::Value::Array(vec!["vhs".into(), "?~/<b>b.glsl".into()])
        );
        assert_eq!(work["custom_shader_animation"].as_str(), Some("always"));
        assert!(reload.is_sensitive(), "applied: Reload is back");
        assert_ne!(
            row_titled::<adw::ActionRow>(&group, "vhs")
                .subtitle()
                .as_deref(),
            Some("Not applied yet"),
            "the applied list now holds it"
        );

        // Markup in a failed file's name and error, and in library names, stays text in
        // every row, the expander's subtitle and the Add list included.
        let tricky = vec![entry("<b>x"), entry("a&b.glsl")];
        draft.config.borrow_mut().profiles.insert(
            "tricky".to_string(),
            tililix_core::Profile {
                custom_shaders: tricky.clone(),
                ..Default::default()
            },
        );
        let tricky_status = Rc::new(FakeStatus::default());
        *tricky_status.files.borrow_mut() = vec![
            FileStatus::Failed {
                first: "<b>x:1: error: <i>".into(),
                more: vec![],
            },
            FileStatus::Ready,
        ];
        let applied_tricky: AppliedShaders = Rc::new(move |_: &str| Some(tricky.clone()));
        let tricky_library = Rc::new(FakeLibrary::default());
        *tricky_library.names.borrow_mut() = ["<b>x", "<u>y</u>", "z\u{202E}\u{7}"]
            .map(String::from)
            .to_vec();
        let tricky_group = build_group_with(
            &draft.config.borrow().profiles["tricky"].clone(),
            &Rc::new(RefCell::new("tricky".to_string())),
            &draft,
            tricky_status,
            applied_tricky,
            tricky_library,
        );
        let tricky_window = gtk4::Window::new();
        tricky_window.set_child(Some(&tricky_group));
        tricky_window.present();
        pump(100);
        let shown = shown_texts(&tricky_group);
        for text in [
            "Failed: <b>x",
            "<b>x",
            "<b>x:1: error: <i>",
            "a&b",
            "<u>y</u>",
            "z",
        ] {
            assert!(
                shown.iter().any(|s| s == text),
                "{text:?} not shown as text: {shown:?}"
            );
        }
        assert_eq!(add_choices(&tricky_group), ["<u>y</u>", "z"]);
        for widget in descendants(tricky_group.upcast_ref()) {
            if let Some(row) = widget.downcast_ref::<adw::PreferencesRow>() {
                assert!(!row.uses_markup(), "{:?} uses markup", row.title());
            }
            let in_add_list = widget
                .ancestor(gtk4::ListBox::static_type())
                .is_some_and(|list| list.ancestor(gtk4::Popover::static_type()).is_some());
            if let Some(label) = widget.downcast_ref::<gtk4::Label>().filter(|_| in_add_list) {
                assert!(!label.uses_markup(), "{:?} uses markup", label.text());
            }
        }

        // A full chain: the file is imported, the chain left alone, and the row says why.
        let sixteen: Vec<ShaderPath> = (0..MAX_SHADERS).map(|i| entry(&format!("s{i}"))).collect();
        let full_draft = super::super::DraftState::new(app.config());
        full_draft.config.borrow_mut().profiles.insert(
            "full".to_string(),
            tililix_core::Profile {
                custom_shaders: sixteen.clone(),
                ..Default::default()
            },
        );
        let full_library = Rc::new(FakeLibrary::default());
        let full_group = build_group_with(
            &full_draft.config.borrow().profiles["full"].clone(),
            &Rc::new(RefCell::new("full".to_string())),
            &full_draft,
            Rc::new(FakeStatus::default()),
            Rc::new(move |_: &str| Some(sixteen.clone())),
            full_library.clone(),
        );
        let full_window = gtk4::Window::new();
        full_window.set_child(Some(&full_group));
        full_window.present();
        pump(50);
        button_labelled(&full_group, "Import…").emit_clicked();
        assert_eq!(full_library.imports.borrow().len(), 1, "still imported");
        assert!(!full_draft.dirty.get(), "the chain is unchanged");
        assert_eq!(entries_of(&full_draft, "full").len(), MAX_SHADERS);
        assert_eq!(
            row_titled::<adw::ActionRow>(&full_group, "Shader Library")
                .subtitle()
                .as_deref(),
            Some("Imported new; not added: the chain already holds 16 shaders")
        );
        full_window.close();

        // An empty library says so and offers nothing until a file appears.
        let empty_library = Rc::new(FakeLibrary::default());
        let empty_group = build_group_with(
            &profile,
            &name,
            &draft,
            Rc::new(FakeStatus::default()),
            Rc::new(|_: &str| None),
            empty_library.clone(),
        );
        let empty_window = gtk4::Window::new();
        empty_window.set_child(Some(&empty_group));
        empty_window.present();
        pump(50);
        let add = row_titled::<adw::ActionRow>(&empty_group, "Add Shader");
        assert_eq!(
            add.subtitle().as_deref(),
            Some("The library is empty: import a shader or open its folder")
        );
        assert!(add_choices(&empty_group).is_empty());
        let open = descendants(empty_group.upcast_ref())
            .into_iter()
            .find_map(|w| w.downcast::<gtk4::MenuButton>().ok())
            .expect("the Add button");
        assert!(open.is_sensitive(), "openable, to look again");
        empty_library.names.borrow_mut().push("fresh".into());
        open_add_list(&empty_group);
        assert_eq!(add_choices(&empty_group), ["fresh"]);
        close_add_list(&empty_group);

        empty_window.close();
        tricky_window.close();
        window.close();
        let _ = std::fs::remove_dir_all(&home);
    }

    /// The draft list of `profile`.
    fn entries_of(draft: &DraftState, profile: &str) -> Vec<ShaderPath> {
        draft.config.borrow().profiles[profile]
            .custom_shaders
            .clone()
    }
}
