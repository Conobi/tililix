//! The profile editor's "Shaders" section, the last of the profile page: one list
//! of every library shader with a check box on the right, the ticked ones first
//! in apply order (drag handle on the left, Alt+Up/Down), the rest
//! alphabetically; header icon buttons to import a shader, open the shader
//! folder and reload; "Shaders animation" below. Edits go to the draft until Apply; file statuses come from
//! the running app through [`ShaderStatusSource`] and describe the applied
//! profile. The ordering rules live in `tililix_core::shader_chain`. The editor
//! never touches GL or the loader, and adds library names only: path entries
//! come from the config file.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use gtk4::prelude::*;
use libadwaita as adw;
use libadwaita::prelude::*;
use tililix_core::config::shader_entry_text;
use tililix_core::list::move_entry;
use tililix_core::profile::MAX_SHADERS;
use tililix_core::profile::{library_entry_text, resolve_shader_path};
use tililix_core::shader_chain::{
    list_summary, readable_title, shader_rows, tick, untick, ShaderRow, TickOutcome,
};
use tililix_core::{ShaderAnimation, ShaderPath};
use tililix_i18n::{gettext, gettext_f, gettext_noop, ngettext_f, Lang};
use tililix_render::shader::header::cap_description;
use tililix_render::text::display_safe;

use super::{profile_editor, DraftState, ProfileEdit};
use crate::shader_library::{ImportError, Imported, OpenFolderError};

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

/// The "Shaders animation" combo's label for `mode`, in [`animation_index`] order.
fn animation_label(mode: ShaderAnimation) -> String {
    match mode {
        // Translators: [option] Preferences › Profile › Shaders animation. Shaders never animate. Max 20 chars.
        ShaderAnimation::Off => gettext("Off"),
        // Translators: [option] Preferences › Profile › Shaders animation. Only the focused pane animates. Max 20 chars.
        ShaderAnimation::Focused => gettext("When focused"),
        // Translators: [option] Preferences › Profile › Shaders animation. Every visible pane animates. Max 20 chars.
        ShaderAnimation::Always => gettext("Always"),
    }
}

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

/// The row title: the library name, or a path entry's file stem, made readable
/// (`cursor_tail` → "Cursor tail"); the entry as written when a path has no file stem (the
/// tooltip always shows it). Without control or bidi characters (a file name may hold any).
fn file_title(entry: &ShaderPath) -> String {
    let readable = match entry.library_name() {
        Some(name) => readable_title(name),
        None => Path::new(&entry.raw)
            .file_stem()
            .map(|stem| readable_title(&stem.to_string_lossy()))
            .unwrap_or_else(|| shader_entry_text(entry)),
    };
    display_safe(&readable)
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

/// A file row's text: plain text, never markup.
#[derive(Debug, Clone, PartialEq, Eq)]
struct RowText {
    subtitle: String,
    tooltip: Option<String>,
}

/// The subtitle is the status only (never the name, which is the title); the tooltip shows
/// the entry as written, then a failure's next lines. The entry is shown without control or
/// bidi characters; failure lines arrive already cleaned.
fn row_text(entry: &ShaderPath, state: &RowState) -> RowText {
    let written = display_safe(&shader_entry_text(entry));
    let status = |subtitle: &str| RowText {
        subtitle: subtitle.to_owned(),
        tooltip: Some(written.clone()),
    };
    match state {
        // Translators: [status] Preferences › Shaders list › Shader row. The shader was added or changed and Apply was not pressed yet. Max 40 chars.
        RowState::NotApplied => status(&gettext("Not applied yet")),
        RowState::Unknown => status(""),
        // Translators: [status] Preferences › Shaders list › Shader row. The shader is being compiled. Max 40 chars.
        RowState::Status(FileStatus::Pending) => status(&gettext("Compiling…")),
        // Translators: [status] Preferences › Shaders list › Shader row. The shader compiled and runs. Max 40 chars.
        RowState::Status(FileStatus::Ready) => status(&gettext("Ready")),
        // Translators: [status] Preferences › Shaders list › Shader row. The shader file is missing, so the shader is left out. Max 40 chars.
        RowState::Status(FileStatus::Skipped) => status(&gettext("Skipped: file not found")),
        RowState::Status(FileStatus::Failed { first, more }) => RowText {
            subtitle: first.clone(),
            tooltip: Some(
                std::iter::once(&written)
                    .chain(more.iter().take(TOOLTIP_LINES))
                    .cloned()
                    .collect::<Vec<_>>()
                    .join("\n"),
            ),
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
    fn open_folder(&self) -> Result<(), OpenFolderError>;
    /// The description of each entry's file (off the main thread in the app), in order;
    /// `done` runs on the main thread.
    fn describe(&self, entries: Vec<ShaderPath>, done: Box<dyn FnOnce(Vec<Option<String>>)>);
}

/// The library source the editor holds.
pub(crate) type ShaderLibrary = Rc<dyn ShaderLibrarySource>;

/// The Import Shader dialog: "GLSL shaders" first, then "All files"; opens in the home
/// folder (the shipped shaders are already in the library).
fn import_dialog() -> gtk4::FileDialog {
    let glsl = gtk4::FileFilter::new();
    // Translators: [option] Preferences › Import Shader dialog › File type filter. Keep “GLSL”: a language name. Max 30 chars.
    glsl.set_name(Some(&gettext("GLSL shaders")));
    glsl.add_pattern("*.glsl");
    let all = gtk4::FileFilter::new();
    // Translators: [option] Preferences › Import Shader dialog › File type filter. Shows every file. Max 30 chars.
    all.set_name(Some(&gettext("All files")));
    all.add_pattern("*");
    let filters = gio::ListStore::new::<gtk4::FileFilter>();
    filters.append(&glsl);
    filters.append(&all);
    let dialog = gtk4::FileDialog::builder()
        // Translators: [window-title] Import Shader dialog. Picks a shader file to copy into the shader library. Max 40 chars.
        .title(gettext("Import Shader"))
        // Translators: [button] Import Shader dialog › Accept button. Copies the chosen file into the library. Max 20 chars.
        .accept_label(gettext("Import"))
        .modal(true)
        .filters(&filters)
        .default_filter(&glsl)
        .build();
    dialog.set_initial_folder(Some(&gio::File::for_path(glib::home_dir())));
    dialog
}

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

    /// The import dialog, in the home folder.
    fn pick_import(&self, anchor: &gtk4::Widget, chosen: Box<dyn FnOnce(PathBuf)>) {
        let dialog = import_dialog();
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
            done(copy.await.unwrap_or(Err(ImportError::Interrupted)));
        });
    }

    /// An `adw::AlertDialog`; its heading is plain text.
    fn confirm_replace(&self, anchor: &gtk4::Widget, name: &str, done: Box<dyn FnOnce(bool)>) {
        let dialog = adw::AlertDialog::new(
            Some(&gettext_f(
                // Translators: [dialog-heading] Preferences › Shaders › Replace dialog. An imported file has the same name as a library shader; keep your language's quotes. {name}: the shader's name, e.g. `crt`. Max 50 chars.
                "Replace “{name}”?",
                &[("name", &crate::bidi::user_text(name))],
            )),
            Some(&gettext(
                // Translators: [dialog-body] Preferences › Shaders › Replace dialog. Explains why it asks.
                "The shader library already has a shader with this name.",
            )),
        );
        // Translators: [dialog-response] Preferences › Shaders › Replace dialog. Closes the dialog and imports nothing. Max 20 chars.
        let cancel = gettext("Cancel");
        // Translators: [dialog-response] Preferences › Shaders › Replace dialog. Overwrites the library's shader with the imported file. Max 20 chars.
        let replace = gettext("Replace");
        dialog.add_responses(&[("cancel", &cancel), ("replace", &replace)]);
        dialog.set_response_appearance("replace", adw::ResponseAppearance::Destructive);
        dialog.set_default_response(Some("cancel"));
        dialog.set_close_response("cancel");
        dialog.choose(Some(anchor), gio::Cancellable::NONE, move |response| {
            done(response == "replace");
        });
    }

    /// `xdg-open` with the user's own `GDK_DEBUG`, for an absolute folder only.
    fn open_folder(&self) -> Result<(), OpenFolderError> {
        crate::preferences::open_files_folder(&self.folder(), &crate::preferences::open_with_xdg)
    }

    /// Resolves each entry like the shader registry does, then reads the descriptions on
    /// GIO's blocking pool.
    fn describe(&self, entries: Vec<ShaderPath>, done: Box<dyn FnOnce(Vec<Option<String>>)>) {
        let home = std::env::var_os("HOME")
            .filter(|home| !home.is_empty())
            .map(PathBuf::from);
        let config_dir = crate::config_watcher::config_dir();
        let paths: Vec<Option<PathBuf>> = entries
            .iter()
            .map(|e| resolve_shader_path(&e.raw, home.as_deref(), &config_dir).ok())
            .collect();
        let read = gio::spawn_blocking(move || {
            let found: Vec<PathBuf> = paths.iter().flatten().cloned().collect();
            let mut described = crate::shader_library::describe(&found).into_iter();
            paths
                .iter()
                .map(|path| path.as_ref().and_then(|_| described.next().flatten()))
                .collect::<Vec<_>>()
        });
        glib::spawn_future_local(async move {
            if let Ok(descriptions) = read.await {
                done(descriptions);
            }
        });
    }
}

/// The applied profile's shader list; `None` when no profile of that name is applied.
type AppliedShaders = Rc<dyn Fn(&str) -> Option<Vec<ShaderPath>>>;

/// The "Shaders" section: header icon buttons (import, open folder, reload), a note line,
/// the ticked/unticked shader list and "Shaders animation". Edits go to the draft until Apply.
/// In a `--no-shaders` session its description says shaders are off.
pub(super) fn build_shaders_group(
    profile: &tililix_core::Profile,
    current_name: &Rc<RefCell<String>>,
    draft: &Rc<DraftState>,
    status: ShaderStatus,
) -> adw::PreferencesGroup {
    let group = build_group_with(
        profile,
        current_name,
        draft,
        status,
        applied_from_app(),
        Rc::new(DiskLibrary),
    );
    if let Some(note) = session_note(crate::shaders::registry().disabled()) {
        group.set_description(Some(glib::markup_escape_text(&note).as_str()));
    }
    group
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

/// Widget name of every shader row (tests find the rows by it).
const SHADER_ROW_NAME: &str = "shader-row";
/// Widget name of the empty-library row.
const EMPTY_ROW_NAME: &str = "shader-empty";
/// Widget name of the "Import…" row.
const IMPORT_ROW_NAME: &str = "shader-import";
/// Widget name of a ticked row's status label.
const STATUS_LABEL_NAME: &str = "shader-status";
/// The "Shaders animation" row's subtitle, in the combo's option order (a msgid).
const ANIMATION_HELP: &str = gettext_noop(
    // Translators: [row-subtitle] Preferences › Profile › Shaders animation. Describes the options in this order: When focused, Always, Off.
    "When shaders animate: in the focused pane only, in every visible pane, or never.",
);

/// The empty library's one row (a msgid).
const EMPTY_LIBRARY: &str = gettext_noop(
    // Translators: [row-title] Preferences › Shaders list. Shown while the shader library is empty. Keep “.glsl”: a file extension.
    "No shaders yet. Import a .glsl file or drop it into the shader folder.",
);

/// The section's description in a session started with `--no-shaders` (a msgid).
const OFF_FOR_SESSION: &str = gettext_noop(
    // Translators: [group-description] Preferences › Profile › Shaders. Keep “--no-shaders” as written: a command-line option.
    "Shaders are off for this session (started with --no-shaders). Changes are saved and apply at the next normal start.",
);

/// What the section says above its list: why no shader runs, in a `--no-shaders` session.
fn session_note(disabled: bool) -> Option<String> {
    disabled.then(|| gettext(OFF_FOR_SESSION))
}

/// What a drag of a ticked row's handle carries: the section it left and the entry, so a drop
/// from another list (or any other payload) is refused and a stale index is caught.
#[derive(Debug, Clone, PartialEq, glib::Boxed)]
#[boxed_type(name = "TililixShaderDrag")]
struct ShaderDrag {
    list: u64,
    from: usize,
    entry: ShaderPath,
}

/// `name` lowercased, with each run of `-`, `_` and whitespace made one space.
fn title_key(name: &str) -> String {
    let spaced = name.replace(['-', '_'], " ");
    spaced
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

/// `description` without a leading "<title>:" (equal to the title once case, whitespace runs,
/// `-` and `_` are ignored) and with the first letter of what remains capitalised; unchanged
/// when it does not start that way or nothing would remain.
fn without_title(title: &str, description: &str) -> String {
    let title = title_key(title);
    let rest = description
        .split_once(':')
        .filter(|(head, _)| !title.is_empty() && title_key(head) == title)
        .map(|(_, rest)| rest.trim());
    match rest {
        Some(rest) if !rest.is_empty() => {
            let mut chars = rest.chars();
            let first = chars.next().expect("rest is not empty");
            first.to_uppercase().chain(chars).collect()
        }
        _ => description.to_owned(),
    }
}

/// A row on screen and the shader it shows, which identifies it across rebuilds.
struct Shown {
    key: String,
    /// The entry the row stands for (an unticked name as the entry ticking would store).
    entry: ShaderPath,
    row: adw::ActionRow,
    check: gtk4::CheckButton,
    /// The status label of a ticked row.
    status: Option<gtk4::Label>,
}

/// Where the keyboard focus was before a rebuild: the shader's row, or its check box.
struct FocusSpot {
    key: String,
    on_check: bool,
}

/// The focus key of the "Import…" row (no shader key starts like this).
const IMPORT_KEY: &str = "import";

/// A library shader's identity across ticking and unticking.
fn name_key(name: &str) -> String {
    format!("name:{name}")
}

/// A chain entry's identity: its library name (shared with its unticked row), else its path.
fn entry_key(entry: &ShaderPath) -> String {
    entry
        .library_name()
        .map_or_else(|| format!("path:{}", shader_entry_text(entry)), name_key)
}

/// Hands each Shaders section its own drag identity.
static NEXT_LIST_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

/// A flat icon button with a tooltip that doubles as its accessible label.
fn icon_button(icon: &str, label: &str) -> gtk4::Button {
    let button = gtk4::Button::from_icon_name(icon);
    button.add_css_class("flat");
    button.set_valign(gtk4::Align::Center);
    button.set_tooltip_text(Some(label));
    button.update_property(&[gtk4::accessible::Property::Label(label)]);
    button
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
    let group = adw::PreferencesGroup::builder()
        // Translators: [group-title] Preferences › Profile › Shaders group. Visual effects drawn over the terminal. Max 40 chars.
        .title(glib::markup_escape_text(&gettext("Shaders")).as_str())
        .build();
    let open_folder = icon_button(
        "folder-open-symbolic",
        // Translators: [tooltip] Preferences › Shaders › Folder button. Opens the shader library folder in the file manager. Also the accessible name. Max 40 chars.
        &gettext("Open shader folder"),
    );
    let reload = icon_button(
        "view-refresh-symbolic",
        // Translators: [tooltip] Preferences › Shaders › Reload button. Reads the shader files again. Also the accessible name. Max 40 chars.
        &gettext("Reload shaders"),
    );
    let header = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
    header.append(&open_folder);
    header.append(&reload);
    group.set_header_suffix(Some(&header));

    // One boxed list: the collapsible shader list, then the animation mode.
    let expander = adw::ExpanderRow::builder()
        // Translators: [row-title] Preferences › Profile › Shaders. Opens the list of library shaders to tick. Max 30 chars.
        .title(gettext("Shaders list"))
        .expanded(false)
        .use_markup(false)
        .build();
    let import = adw::ActionRow::builder()
        // Translators: [row-title] Preferences › Shaders list. Opens a file dialog to add a shader file to the library. Max 30 chars.
        .title(gettext("Import…"))
        .activatable(true)
        .use_markup(false)
        .name(IMPORT_ROW_NAME)
        .build();
    import.add_prefix(&gtk4::Image::from_icon_name("document-open-symbolic"));
    expander.add_row(&import);
    group.add(&expander);
    let animation = adw::ComboRow::builder()
        // Translators: [row-title] Preferences › Profile › Shaders. Picks when shaders animate. Max 30 chars.
        .title(gettext("Shaders animation"))
        .subtitle(gettext(ANIMATION_HELP))
        .model(&gtk4::StringList::new(
            &[
                ShaderAnimation::Off,
                ShaderAnimation::Focused,
                ShaderAnimation::Always,
            ]
            .map(animation_label)
            .iter()
            .map(String::as_str)
            .collect::<Vec<_>>(),
        ))
        .selected(animation_index(profile.custom_shader_animation))
        .use_markup(false)
        .build();
    group.add(&animation);

    // Why the last import or Open shader folder failed; hidden when there is nothing to say.
    let note = gtk4::Label::builder()
        .use_markup(false)
        .wrap(true)
        .xalign(0.0)
        .visible(false)
        .build();
    note.add_css_class("dim-label");
    note.add_css_class("caption");
    group.add(&note);

    let rows = Rc::new(ShaderRows {
        id: NEXT_LIST_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
        expander: expander.downgrade(),
        import_row: import.downgrade(),
        in_expander: RefCell::default(),
        descriptions: RefCell::default(),
        note: note.downgrade(),
        reload: reload.downgrade(),
        library_names: RefCell::new(library.names()),
        library_note: RefCell::default(),
        shown: RefCell::default(),
        built: RefCell::default(),
        current_name: Rc::clone(current_name),
        draft: Rc::clone(draft),
        status: Rc::clone(&status),
        applied,
        library: Rc::clone(&library),
        edit: profile_editor(current_name, draft),
    });

    {
        let rows = Rc::downgrade(&rows);
        reload.connect_clicked(move |_| {
            if let Some(rows) = rows.upgrade() {
                if !rows.draft.dirty.get() {
                    rows.status.reload(&rows.current_name.borrow());
                }
                rows.reread_library();
            }
        });
    }
    {
        let rows = Rc::downgrade(&rows);
        import.connect_activated(move |row| {
            if let Some(rows) = rows.upgrade() {
                let anchor = row.clone().upcast::<gtk4::Widget>();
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
                let note = rows.library.open_folder().err().map(|e| {
                    log::warn!("could not open the shader folder: {e}");
                    gettext_f(
                        // Translators: [label] Preferences › Shaders › Note under the list. The shader folder could not be opened in the file manager. {reason}: why, from the system, e.g. `the folder shaders is not an absolute path`.
                        "Could not open the folder: {reason}",
                        &[("reason", &e.message(Lang::Ui))],
                    )
                });
                *rows.library_note.borrow_mut() = note;
                rows.refresh();
            }
        });
    }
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
                    rows.update_statuses();
                }
            }
        }))
    };
    let watch = RefCell::new(Some(watch));
    group.connect_destroy(move |_| {
        watch.take();
    });

    // Each showing reads the library again; Apply buttons register after the page is built,
    // so they are followed from here too.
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
                            rows.update_statuses();
                        }
                    });
                    followed.borrow_mut().push(button.downgrade());
                }
            }
            rows.reread_library();
        });
    }

    rows.refresh();
    group
}

/// The section's live part: rebuilds the shader list from the draft chain, the applied
/// chain, the statuses and the library. Holds widgets weakly, so the group owns it and not
/// the other way round.
struct ShaderRows {
    /// This section's identity in drag payloads (see [`ShaderDrag`]).
    id: u64,
    expander: glib::WeakRef<adw::ExpanderRow>,
    /// The "Import…" row, kept last in the expander.
    import_row: glib::WeakRef<adw::ActionRow>,
    /// Every row this section added to the expander (shader rows and the empty-library row).
    in_expander: RefCell<Vec<gtk4::Widget>>,
    /// Descriptions read so far, by row key (see [`entry_key`]); `None` = the file has none.
    descriptions: RefCell<HashMap<String, Option<String>>>,
    note: glib::WeakRef<gtk4::Label>,
    reload: glib::WeakRef<gtk4::Button>,
    /// The library as last read: when the section was built or shown, on Reload and after an
    /// import.
    library_names: RefCell<Vec<String>>,
    /// Why the last import or "Open shader folder" failed, or why an import was not ticked.
    library_note: RefCell<Option<String>>,
    /// The rows on screen, in list order, ticked first.
    shown: RefCell<Vec<Shown>>,
    /// The chain and library the rows were built from: while they hold, a status or Apply
    /// change only updates subtitles in place.
    built: RefCell<(Vec<ShaderPath>, Vec<String>)>,
    current_name: Rc<RefCell<String>>,
    draft: Rc<DraftState>,
    status: ShaderStatus,
    applied: AppliedShaders,
    library: ShaderLibrary,
    edit: ProfileEdit,
}

impl ShaderRows {
    /// The draft profile's chain.
    fn entries(&self) -> Vec<ShaderPath> {
        self.draft
            .config
            .borrow()
            .profiles
            .get(self.current_name.borrow().as_str())
            .map(|p| p.custom_shaders.clone())
            .unwrap_or_default()
    }

    /// Runs `edit` on a copy of the chain and stores it in the draft (enabling Apply) only
    /// when `edit` reports a change, so a no-op never dirties the draft. Returns that report.
    fn edit_chain(self: &Rc<Self>, edit: impl FnOnce(&mut Vec<ShaderPath>) -> bool) -> bool {
        let mut chain = self.entries();
        let changed = edit(&mut chain);
        if changed {
            (self.edit)(&|p| p.custom_shaders.clone_from(&chain));
        }
        self.refresh();
        changed
    }

    /// Ticks the library shader `name`: appended to the end of the ticked group, once.
    fn tick_name(self: &Rc<Self>, name: &str) -> TickOutcome {
        let mut outcome = TickOutcome::InChain;
        self.edit_chain(|chain| {
            outcome = tick(chain, name);
            outcome == TickOutcome::Added
        });
        outcome
    }

    /// Moves the ticked row at `from` by `delta` places (the focus follows it, as after any
    /// rebuild); false when it cannot move that way.
    fn move_by(self: &Rc<Self>, from: usize, delta: isize) -> bool {
        let Some(to) = from.checked_add_signed(delta) else {
            return false;
        };
        if to >= self.entries().len() {
            return false;
        }
        self.edit_chain(|chain| move_entry(chain, from, to))
    }

    /// Moves the dragged entry onto the ticked row at `to`. Refused (false) when the payload
    /// left another list, or when its entry is no longer in the chain; when the chain moved
    /// since the drag began, the entry is found again by value.
    fn drop_drag(self: &Rc<Self>, drag: &ShaderDrag, to: usize) -> bool {
        if drag.list != self.id {
            return false;
        }
        self.edit_chain(|chain| {
            let from = if chain.get(drag.from) == Some(&drag.entry) {
                Some(drag.from)
            } else {
                chain.iter().position(|e| e == &drag.entry)
            };
            from.is_some_and(|from| move_entry(chain, from, to))
        })
    }

    /// Reads the library folder again; the list is rebuilt only when it changed.
    fn reread_library(self: &Rc<Self>) {
        *self.library_names.borrow_mut() = self.library.names();
        self.update_statuses();
        self.request_descriptions(true);
    }

    /// Asks for the descriptions of the shown rows (only those not known yet, unless
    /// `everything`); they are filled in place when they arrive, the focus untouched.
    fn request_descriptions(self: &Rc<Self>, everything: bool) {
        let wanted: Vec<(String, ShaderPath)> = {
            let known = self.descriptions.borrow();
            self.shown
                .borrow()
                .iter()
                .filter(|shown| everything || !known.contains_key(&shown.key))
                .map(|shown| (shown.key.clone(), shown.entry.clone()))
                .collect()
        };
        if wanted.is_empty() {
            return;
        }
        let (keys, entries): (Vec<String>, Vec<ShaderPath>) = wanted.into_iter().unzip();
        let rows = Rc::downgrade(self);
        self.library.describe(
            entries,
            Box::new(move |descriptions| {
                let Some(rows) = rows.upgrade() else {
                    return;
                };
                rows.descriptions
                    .borrow_mut()
                    .extend(keys.into_iter().zip(descriptions));
                rows.show_descriptions();
            }),
        );
    }

    /// Puts each shown row's description in its subtitle: without the row's own title when it
    /// starts with it, then cut to the length cap.
    fn show_descriptions(&self) {
        let known = self.descriptions.borrow();
        for shown in self.shown.borrow().iter() {
            let text = known.get(&shown.key).cloned().flatten().unwrap_or_default();
            let text = cap_description(&without_title(&shown.row.title(), &text));
            shown.row.set_subtitle(&display_safe(&text));
        }
    }

    /// Updates the ticked rows' subtitles and tooltips, the note and Reload in place, so the
    /// keyboard focus stays where it is; rebuilds instead when the chain or the library no
    /// longer match the rows on screen.
    fn update_statuses(self: &Rc<Self>) {
        let entries = self.entries();
        let library = self.library_names.borrow().clone();
        if *self.built.borrow() != (entries.clone(), library) {
            return self.refresh();
        }
        let name = self.current_name.borrow().clone();
        let applied = (self.applied)(&name);
        let states = row_states(&entries, applied.as_deref(), &self.status.files(&name));
        for ((entry, state), shown) in entries.iter().zip(&states).zip(self.shown.borrow().iter()) {
            let text = row_text(entry, state);
            if let Some(status) = &shown.status {
                status.set_text(&text.subtitle);
            }
            shown.row.set_tooltip_text(text.tooltip.as_deref());
        }
        self.show_note_and_reload();
    }

    /// The note line (hidden when empty) and Reload's sensitivity.
    fn show_note_and_reload(&self) {
        if let Some(note) = self.note.upgrade() {
            let text = self.library_note.borrow().clone();
            // A translated sentence whose values were cleaned when it was built.
            note.set_text(text.as_deref().unwrap_or_default());
            note.set_visible(text.is_some());
        }
        if let Some(reload) = self.reload.upgrade() {
            reload.set_sensitive(!self.draft.dirty.get());
        }
    }

    /// Where the keyboard focus is in the list: the shader it belongs to, or the Import row.
    fn focus_spot(&self, within: &impl IsA<gtk4::Widget>) -> Option<FocusSpot> {
        let focus = within.root().and_then(|root| root.focus())?;
        if let Some(import) = self.import_row.upgrade() {
            if &focus == import.upcast_ref::<gtk4::Widget>() || focus.is_ancestor(&import) {
                return Some(FocusSpot {
                    key: IMPORT_KEY.to_owned(),
                    on_check: false,
                });
            }
        }
        self.shown.borrow().iter().find_map(|shown| {
            let check = shown.check.upcast_ref::<gtk4::Widget>();
            let on_check = &focus == check || focus.is_ancestor(check);
            let on_row =
                &focus == shown.row.upcast_ref::<gtk4::Widget>() || focus.is_ancestor(&shown.row);
            (on_check || on_row).then(|| FocusSpot {
                key: shown.key.clone(),
                on_check,
            })
        })
    }

    /// Copies `path` into the library and ticks it (once); an existing name is replaced only
    /// once the user agrees; a full chain gets a note instead.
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
                        let full = rows.tick_name(&name) == TickOutcome::Full;
                        *rows.library_note.borrow_mut() = full.then(|| {
                            let max: u32 = MAX_SHADERS.try_into().unwrap_or(u32::MAX);
                            ngettext_f(
                                // Translators: [label] Preferences › Shaders › Import note. The file was imported but not ticked. {name}: the new shader's name, e.g. `crt`. {n}: the most shaders a profile runs, e.g. `16`.
                                "Imported {name}; not added: the chain already holds {n} shader",
                                "Imported {name}; not added: the chain already holds {n} shaders",
                                max,
                                &[("name", &crate::bidi::user_text(&name)), ("n", &max)],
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
                    // i18n-error: ImportError
                    Err(error) => {
                        log::warn!("shader import failed: {error}");
                        *rows.library_note.borrow_mut() = Some(gettext_f(
                            // Translators: [label] Preferences › Shaders › Note under the list. A chosen shader file was not imported. {reason}: why, e.g. `not a regular file (device)`.
                            "Import failed: {reason}",
                            &[("reason", &error.message(Lang::Ui))],
                        ));
                        rows.refresh();
                    }
                }
            }),
        );
    }

    /// Rebuilds the list (ticked rows, unticked rows, or the empty-library row), the note and
    /// Reload's sensitivity.
    fn refresh(self: &Rc<Self>) {
        let (Some(expander), Some(import)) = (self.expander.upgrade(), self.import_row.upgrade())
        else {
            return;
        };
        let focus = self.focus_spot(&expander);
        for row in self.in_expander.take() {
            expander.remove(&row);
        }
        expander.remove(&import);
        let name = self.current_name.borrow().clone();
        let entries = self.entries();
        let applied = (self.applied)(&name);
        let states = row_states(&entries, applied.as_deref(), &self.status.files(&name));
        let full = entries.len() >= MAX_SHADERS;
        let library = self.library_names.borrow().clone();
        let mut shown = Vec::new();
        let mut available = 0;
        for row in shader_rows(&entries, &library) {
            match row {
                ShaderRow::Ticked { index } => {
                    let (Some(entry), Some(state)) = (entries.get(index), states.get(index)) else {
                        continue;
                    };
                    let (row, check, status) = self.ticked_row(index, entry, state);
                    shown.push(Shown {
                        key: entry_key(entry),
                        entry: entry.clone(),
                        row,
                        check,
                        status: Some(status),
                    });
                }
                ShaderRow::Unticked { name } => {
                    let Ok(entry) = ShaderPath::parse(&library_entry_text(&name)) else {
                        continue;
                    };
                    available += 1;
                    let (row, check) = self.unticked_row(&name, full);
                    shown.push(Shown {
                        key: name_key(&name),
                        entry,
                        row,
                        check,
                        status: None,
                    });
                }
            }
        }
        let mut added: Vec<gtk4::Widget> = Vec::new();
        for item in &shown {
            expander.add_row(&item.row);
            added.push(item.row.clone().upcast());
        }
        if library.is_empty() {
            let empty = adw::ActionRow::builder()
                .title(gettext(EMPTY_LIBRARY))
                .use_markup(false)
                .activatable(false)
                .name(EMPTY_ROW_NAME)
                .build();
            empty.add_css_class("dim-label");
            expander.add_row(&empty);
            added.push(empty.upcast());
        }
        expander.add_row(&import);
        expander.set_subtitle(&list_summary(entries.len(), available));
        if let Some(spot) = focus {
            if spot.key == IMPORT_KEY {
                import.grab_focus();
            } else if let Some(target) = shown.iter().find(|s| s.key == spot.key) {
                if spot.on_check {
                    target.check.grab_focus();
                } else {
                    target.row.grab_focus();
                }
            }
        }
        *self.in_expander.borrow_mut() = added;
        *self.shown.borrow_mut() = shown;
        *self.built.borrow_mut() = (entries, library);
        self.show_descriptions();
        self.show_note_and_reload();
        self.request_descriptions(false);
    }

    /// A ticked row: drag handle, name or path, status subtitle, check box; Alt+Up/Down and
    /// drops reorder it.
    fn ticked_row(
        self: &Rc<Self>,
        index: usize,
        entry: &ShaderPath,
        state: &RowState,
    ) -> (adw::ActionRow, gtk4::CheckButton, gtk4::Label) {
        let text = row_text(entry, state);
        let title = file_title(entry);
        let row = adw::ActionRow::builder()
            .title(title.as_str())
            .use_markup(false)
            .name(SHADER_ROW_NAME)
            .build();
        let status = gtk4::Label::builder()
            .label(text.subtitle.as_str())
            .use_markup(false)
            .ellipsize(gtk4::pango::EllipsizeMode::End)
            .max_width_chars(24)
            .valign(gtk4::Align::Center)
            .name(STATUS_LABEL_NAME)
            .build();
        status.add_css_class("dim-label");
        status.add_css_class("caption");
        row.set_tooltip_text(text.tooltip.as_deref());
        let check = gtk4::CheckButton::builder()
            .active(true)
            .valign(gtk4::Align::Center)
            .build();
        check.update_property(&[gtk4::accessible::Property::Label(&title)]);
        row.set_activatable_widget(Some(&check));
        {
            let rows = Rc::downgrade(self);
            check.connect_toggled(move |check| {
                if let Some(rows) = rows.upgrade().filter(|_| !check.is_active()) {
                    rows.edit_chain(|chain| untick(chain, index));
                }
            });
        }

        row.add_suffix(&status);
        let handle = gtk4::Image::from_icon_name("list-drag-handle-symbolic");
        let keys = format!(
            "{} / {}",
            crate::kbd::accel_label(gdk4::Key::Up, gdk4::ModifierType::ALT_MASK),
            crate::kbd::accel_label(gdk4::Key::Down, gdk4::ModifierType::ALT_MASK),
        );
        handle.set_tooltip_text(Some(&gettext_f(
            // Translators: [tooltip] Preferences › Shaders list › Drag handle. Drag the row to change the shader order, or use the keys. {keys}: the keyboard alternative, in GTK's key names, e.g. `Alt+Up / Alt+Down`. Max 60 chars.
            "Drag to reorder ({keys})",
            &[("keys", &keys)],
        )));
        handle.update_property(&[gtk4::accessible::Property::Label(&gettext(
            // Translators: [a11y-name] Preferences › Shaders list › Drag handle. Read by screen readers. Max 20 chars.
            "Reorder",
        ))]);
        handle.set_cursor_from_name(Some("grab"));
        row.add_prefix(&handle);
        row.add_suffix(&check);

        let drag = gtk4::DragSource::new();
        drag.set_actions(gdk4::DragAction::MOVE);
        let payload = ShaderDrag {
            list: self.id,
            from: index,
            entry: entry.clone(),
        };
        drag.connect_prepare(move |_, _, _| {
            Some(gdk4::ContentProvider::for_value(&payload.to_value()))
        });
        {
            let row = row.downgrade();
            drag.connect_drag_begin(move |source, _| {
                if let Some(row) = row.upgrade() {
                    source.set_icon(Some(&gtk4::WidgetPaintable::new(Some(&row))), 0, 0);
                }
            });
        }
        handle.add_controller(drag);

        let drop = gtk4::DropTarget::new(ShaderDrag::static_type(), gdk4::DragAction::MOVE);
        {
            let rows = Rc::downgrade(self);
            drop.connect_drop(move |_, value, _, _| {
                let (Some(rows), Ok(drag)) = (rows.upgrade(), value.get::<ShaderDrag>()) else {
                    return false;
                };
                rows.drop_drag(&drag, index)
            });
        }
        row.add_controller(drop);

        let keys = gtk4::EventControllerKey::new();
        {
            let rows = Rc::downgrade(self);
            keys.connect_key_pressed(move |_, key, _, state| {
                let delta = match key {
                    gdk4::Key::Up => -1,
                    gdk4::Key::Down => 1,
                    _ => return glib::Propagation::Proceed,
                };
                let alt_only = state & gtk4::accelerator_get_default_mod_mask()
                    == gdk4::ModifierType::ALT_MASK;
                match rows.upgrade() {
                    Some(rows) if alt_only && rows.move_by(index, delta) => glib::Propagation::Stop,
                    _ => glib::Propagation::Proceed,
                }
            });
        }
        row.add_controller(keys);
        (row, check, status)
    }

    /// An unticked row: name and check box; ticking appends it to the chain. Insensitive
    /// while the chain is full.
    fn unticked_row(
        self: &Rc<Self>,
        name: &str,
        full: bool,
    ) -> (adw::ActionRow, gtk4::CheckButton) {
        let title = display_safe(&readable_title(name));
        let row = adw::ActionRow::builder()
            .title(title.as_str())
            .use_markup(false)
            .name(SHADER_ROW_NAME)
            .build();
        let check = gtk4::CheckButton::builder()
            .active(false)
            .sensitive(!full)
            .valign(gtk4::Align::Center)
            .build();
        check.update_property(&[gtk4::accessible::Property::Label(&title)]);
        if full {
            let max: u32 = MAX_SHADERS.try_into().unwrap_or(u32::MAX);
            row.set_tooltip_text(Some(&ngettext_f(
                // Translators: [tooltip] Preferences › Shaders list › Unticked shader. Why it cannot be ticked. {n}: the most shaders a profile runs, e.g. `16`.
                "The chain already holds {n} shader",
                "The chain already holds {n} shaders",
                max,
                &[("n", &max)],
            )));
        }
        row.add_suffix(&check);
        row.set_activatable_widget(Some(&check));
        let rows = Rc::downgrade(self);
        let name = name.to_owned();
        check.connect_toggled(move |check| {
            if let Some(rows) = rows.upgrade().filter(|_| check.is_active()) {
                rows.tick_name(&name);
            }
        });
        (row, check)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_description_drops_a_leading_copy_of_the_row_title() {
        assert_eq!(
            without_title("Koi pond", "Koi pond: a few koi swim."),
            "A few koi swim."
        );
        assert_eq!(
            without_title(" koi POND ", "Koi pond : a few koi swim."),
            "A few koi swim.",
            "case and surrounding whitespace do not matter"
        );
        assert_eq!(
            without_title("Rain", "Koi pond: a few koi swim."),
            "Koi pond: a few koi swim.",
            "another name stays"
        );
        assert_eq!(
            without_title("Koi", "Koi pond: a few koi swim."),
            "Koi pond: a few koi swim.",
            "only the whole title before the colon counts"
        );
        assert_eq!(
            without_title("Glitch in", "Glitch-in: new text decodes."),
            "New text decodes.",
            "a hyphen or underscore reads as a space"
        );
        assert_eq!(without_title("Typed  sparks", "typed_sparks: x"), "X");
        let long = format!(
            "Typed sparks: {}.",
            "every key throws sparks ".repeat(5).trim_end()
        );
        assert!(long.chars().count() > tililix_render::shader::header::MAX_DESCRIPTION_CHARS);
        let shown = cap_description(&without_title("Typed sparks", &long));
        assert!(
            !shown.ends_with('…') && shown.ends_with("sparks."),
            "the cap applies after the title is dropped: {shown}"
        );
        assert_eq!(without_title("Rain", "Rain:"), "Rain:");
        assert_eq!(without_title("Rain", "Rain:  "), "Rain:  ");
        assert_eq!(without_title("", ": x"), ": x");
        assert_eq!(without_title("Rain", ""), "");
        assert_eq!(without_title("Éclair", "éclair: ünique."), "Ünique.");
    }

    /// Import… opens in the home folder.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh shader_import_opens_the_home_folder"]
    fn shader_import_opens_the_home_folder() {
        crate::test_display::init_test_display();
        assert_eq!(
            import_dialog().initial_folder().and_then(|f| f.path()),
            Some(glib::home_dir())
        );
    }

    #[test]
    fn the_section_says_when_shaders_are_off_for_the_session() {
        assert_eq!(session_note(false), None);
        assert_eq!(
            session_note(true).as_deref(),
            Some("Shaders are off for this session (started with --no-shaders). Changes are saved and apply at the next normal start.")
        );
    }

    /// A shader entry the tests know to be valid.
    fn entry(text: &str) -> ShaderPath {
        ShaderPath::parse(text).expect("a valid entry")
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
    }

    /// Adversary: an entry whose file name carries a bidi override, a C0 byte and an escape
    /// sequence is shown without them in titles, subtitles and tooltips.
    #[test]
    fn hostile_entries_are_shown_without_controls_or_bidi_overrides() {
        let clean = |text: &str| !text.chars().any(|c| c.is_control() || c == '\u{202E}');
        let hostile = entry("~/s/ev\u{202E}il\u{7}\u{1b}[2J.glsl");
        assert_eq!(file_title(&hostile), "Evil[2J");
        assert_eq!(file_title(&entry("?~/s/cursor_tail.glsl")), "Cursor tail");
        assert_eq!(file_title(&entry("/p/a.frag.glsl")), "A.frag");
        assert_eq!(
            file_title(&entry("~")),
            "~",
            "no file stem: the entry as written"
        );
        assert_eq!(file_title(&entry("/")), "/");
        let failed = RowState::Status(FileStatus::Failed {
            first: "x".into(),
            more: vec![],
        });
        for state in [RowState::NotApplied, RowState::Unknown, failed] {
            let text = row_text(&hostile, &state);
            assert!(clean(&text.subtitle), "{:?}", text.subtitle);
            let tooltip = text.tooltip.unwrap_or_default();
            assert!(tooltip.lines().all(clean), "{tooltip:?}");
        }
    }

    #[test]
    fn animation_entries_follow_the_setting() {
        assert_eq!(
            [
                ShaderAnimation::Off,
                ShaderAnimation::Focused,
                ShaderAnimation::Always
            ]
            .map(animation_label),
            ["Off", "When focused", "Always"]
        );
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

    /// Runs what is already pending on the main context, then returns (bounded).
    fn settle() {
        let ctx = glib::MainContext::default();
        for _ in 0..500 {
            if !ctx.iteration(false) {
                return;
            }
        }
    }

    /// Runs the main loop until `done` holds, failing after 10 s (only reached on failure).
    fn wait_for(what: &str, done: impl FnMut() -> bool) {
        assert!(
            crate::presenter::test_support::pump_until(std::time::Duration::from_secs(10), done),
            "timed out waiting for {what}"
        );
    }

    /// Waits for `window` to be on screen.
    fn wait_mapped(window: &gtk4::Window) {
        wait_for("the window to map", || window.is_mapped());
        settle();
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
        open_error: RefCell<Option<OpenFolderError>>,
        /// Descriptions by entry text; others have none.
        described: RefCell<HashMap<String, String>>,
        /// While set, answers wait in `pending` until the test delivers them.
        hold: std::cell::Cell<bool>,
        pending: RefCell<Vec<Box<dyn FnOnce()>>>,
        describes: std::cell::Cell<usize>,
    }

    impl FakeLibrary {
        /// Delivers every held description answer.
        fn deliver(&self) {
            let pending: Vec<_> = self.pending.borrow_mut().drain(..).collect();
            for answer in pending {
                answer();
            }
        }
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
        fn open_folder(&self) -> Result<(), OpenFolderError> {
            self.opened.set(self.opened.get() + 1);
            self.open_error.borrow().clone().map_or(Ok(()), Err)
        }
        /// The scripted descriptions, at once or held.
        fn describe(&self, entries: Vec<ShaderPath>, done: Box<dyn FnOnce(Vec<Option<String>>)>) {
            self.describes.set(self.describes.get() + 1);
            let answer: Vec<Option<String>> = entries
                .iter()
                .map(|e| self.described.borrow().get(&e.raw).cloned())
                .collect();
            if self.hold.get() {
                self.pending
                    .borrow_mut()
                    .push(Box::new(move || done(answer)));
            } else {
                done(answer);
            }
        }
    }

    /// The shader rows (and the empty-library row) under `root`, in order.
    fn list_rows(root: &impl IsA<gtk4::Widget>) -> Vec<adw::ActionRow> {
        descendants(root.upcast_ref())
            .into_iter()
            .filter(|w| w.widget_name() == SHADER_ROW_NAME || w.widget_name() == EMPTY_ROW_NAME)
            .filter_map(|w| w.downcast::<adw::ActionRow>().ok())
            .collect()
    }

    /// The status a ticked row shows on its right; empty for others.
    fn status_of(row: &adw::ActionRow) -> String {
        descendants(row.upcast_ref())
            .into_iter()
            .filter(|w| w.widget_name() == STATUS_LABEL_NAME)
            .find_map(|w| w.downcast::<gtk4::Label>().ok())
            .map(|label| label.text().to_string())
            .unwrap_or_default()
    }

    /// The description under a row's title.
    fn description_of(root: &impl IsA<gtk4::Widget>, title: &str) -> String {
        list_row(root, title)
            .subtitle()
            .map(|s| s.to_string())
            .unwrap_or_default()
    }

    /// Activates the "Import…" row.
    fn import_row(root: &impl IsA<gtk4::Widget>) {
        let row = descendants(root.upcast_ref())
            .into_iter()
            .find(|w| w.widget_name() == IMPORT_ROW_NAME)
            .and_then(|w| w.downcast::<adw::ActionRow>().ok())
            .expect("the Import row");
        row.emit_by_name::<()>("activated", &[]);
    }

    /// The check box of a shader row; `None` for the placeholder.
    fn check_of(row: &adw::ActionRow) -> Option<gtk4::CheckButton> {
        descendants(row.upcast_ref())
            .into_iter()
            .find_map(|w| w.downcast::<gtk4::CheckButton>().ok())
    }

    /// (title, ticked, status) of every row: what the user reads, in order.
    fn listed(root: &impl IsA<gtk4::Widget>) -> Vec<(String, Option<bool>, String)> {
        list_rows(root)
            .iter()
            .map(|row| {
                (
                    row.title().to_string(),
                    check_of(row).map(|c| c.is_active()),
                    status_of(row),
                )
            })
            .collect()
    }

    /// The row titled `title` in the shader list.
    fn list_row(root: &impl IsA<gtk4::Widget>, title: &str) -> adw::ActionRow {
        list_rows(root)
            .into_iter()
            .find(|row| row.title() == title)
            .unwrap_or_else(|| panic!("no shader row {title:?}"))
    }

    /// Whether `row` carries a drag handle.
    fn has_handle(row: &adw::ActionRow) -> bool {
        descendants(row.upcast_ref()).iter().any(|w| {
            w.downcast_ref::<gtk4::Image>()
                .and_then(gtk4::Image::icon_name)
                .is_some_and(|name| name == "list-drag-handle-symbolic")
        })
    }

    /// The order of `row`'s handle, title, status label and check box, left
    /// to right.
    fn layout(row: &adw::ActionRow) -> Vec<&'static str> {
        let title = row.title();
        descendants(row.upcast_ref())
            .iter()
            .filter_map(|w| {
                if w.is::<gtk4::CheckButton>() {
                    Some("check")
                } else if w.widget_name() == STATUS_LABEL_NAME {
                    Some("status")
                } else if w
                    .downcast_ref::<gtk4::Label>()
                    .is_some_and(|l| l.label() == title)
                {
                    Some("title")
                } else if w
                    .downcast_ref::<gtk4::Image>()
                    .and_then(gtk4::Image::icon_name)
                    .is_some_and(|name| name == "list-drag-handle-symbolic")
                {
                    Some("handle")
                } else {
                    None
                }
            })
            .collect()
    }

    /// The first controller of type `T` on `widget`.
    fn controller<T: IsA<glib::Object>>(widget: &impl IsA<gtk4::Widget>) -> Option<T> {
        let list = widget.observe_controllers();
        (0..list.n_items())
            .filter_map(|i| list.item(i))
            .find_map(|item| item.downcast::<T>().ok())
    }

    /// Presses Alt+`key` on `row` through its key controller.
    fn alt_key(row: &adw::ActionRow, key: gdk4::Key) -> bool {
        use glib::translate::IntoGlib;
        let keys: gtk4::EventControllerKey = controller(row).expect("a key controller");
        keys.emit_by_name::<bool>(
            "key-pressed",
            &[&key.into_glib(), &0u32, &gdk4::ModifierType::ALT_MASK],
        )
    }

    /// What a drag of `row`'s handle would carry, as its drag source prepares it.
    fn drag_payload(row: &adw::ActionRow) -> glib::Value {
        let handle = descendants(row.upcast_ref())
            .into_iter()
            .find(|w| {
                w.downcast_ref::<gtk4::Image>()
                    .and_then(gtk4::Image::icon_name)
                    .is_some_and(|name| name == "list-drag-handle-symbolic")
            })
            .expect("a drag handle");
        let source: gtk4::DragSource = controller(&handle).expect("a drag source");
        let provider = source
            .emit_by_name::<Option<gdk4::ContentProvider>>("prepare", &[&0.0f64, &0.0f64])
            .expect("a payload");
        provider
            .value(ShaderDrag::static_type())
            .expect("the payload is a shader drag")
    }

    /// Drops `payload` onto `target`, as a drag ends there.
    fn drop_onto(target: &adw::ActionRow, payload: glib::Value) -> bool {
        let drop: gtk4::DropTarget = controller(target).expect("a drop target");
        // The signal carries a GValue holding the payload.
        let carried = glib::value::BoxedValue(payload);
        drop.emit_by_name::<bool>("drop", &[&carried, &0.0f64, &0.0f64])
    }

    /// The one-shaders-list section: ticked rows first in chain order with status and a
    /// handle, unticked rows alphabetical; tick, untick, drag and Alt+Up/Down edit the draft
    /// (no-ops never do); header icon buttons import (ticking, asking before replacing, a
    /// note when full), open the folder and reload (re-reading the library); "Shaders
    /// animation" below; Apply writes the TOML; all text plain.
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
        library.described.borrow_mut().extend([
            ("crt".to_owned(), "Old screen glow".to_owned()),
            ("vhs".to_owned(), "Tape <b>noise</b>".to_owned()),
            ("~/<b>b.glsl".to_owned(), "A path's own comment".to_owned()),
        ]);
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
        wait_mapped(&window);
        wait_for("the library to be read", || library.listings.get() >= 1);
        assert!(!draft.dirty.get(), "building the group edits nothing");
        assert!(
            library.listings.get() >= 1,
            "the library is read when shown"
        );

        // One boxed list: "Shaders list" (collapsed, with a summary), then the animation.
        let expander = row_titled::<adw::ExpanderRow>(&group, "Shaders list");
        assert!(!expander.is_expanded(), "collapsed by default");
        assert_eq!(
            expander.property::<String>("subtitle"),
            "2 active · 3 available"
        );
        let animation = row_titled::<adw::ComboRow>(&group, "Shaders animation");
        assert_eq!(animation.subtitle().as_deref(), Some(ANIMATION_HELP));
        assert_eq!(
            expander.parent(),
            animation.parent(),
            "two rows of the same boxed list"
        );
        assert!(
            descendants(group.upcast_ref())
                .iter()
                .all(|w| w.tooltip_text().as_deref() != Some("Import shader…")),
            "no Import button in the header"
        );
        let last_row = descendants(expander.upcast_ref())
            .into_iter()
            .filter_map(|w| w.downcast::<adw::PreferencesRow>().ok())
            .last()
            .expect("rows");
        assert_eq!(
            last_row.widget_name(),
            IMPORT_ROW_NAME,
            "Import… closes the list"
        );

        // Titles read like words; descriptions come from the files, as text.
        assert_eq!(description_of(&group, "Crt"), "Old screen glow");
        assert_eq!(
            description_of(&group, "Vhs"),
            "Tape <b>noise</b>",
            "unticked too"
        );
        assert_eq!(description_of(&group, "<b>b"), "A path's own comment");
        assert_eq!(
            description_of(&group, "CRT"),
            "",
            "no comment, no description"
        );
        assert!(!list_row(&group, "Vhs").uses_markup());

        let row = |t: &str, ticked: bool, sub: &str| (t.to_owned(), Some(ticked), sub.to_owned());
        assert_eq!(
            listed(&group),
            [
                row("Crt", true, "Compiling…"),
                row("<b>b", true, "Compiling…"),
                row("<i>x", false, ""),
                row("CRT", false, ""),
                row("Vhs", false, ""),
            ],
            "ticked in chain order with a status, then the rest alphabetically"
        );
        assert!(has_handle(&list_row(&group, "Crt")));
        assert!(
            descendants(list_row(&group, "Crt").upcast_ref())
                .iter()
                .any(|w| w.tooltip_text().as_deref()
                    == Some("Drag to reorder (Alt+Up / Alt+Down)")),
            "the handle names the keys the row binds"
        );
        assert!(
            !has_handle(&list_row(&group, "Vhs")),
            "no handle when unticked"
        );
        assert_eq!(
            layout(&list_row(&group, "Crt")),
            ["handle", "title", "status", "check"],
            "a ticked row leads with its handle and ends with its check box"
        );
        assert_eq!(
            layout(&list_row(&group, "Vhs")),
            ["title", "check"],
            "an unticked row ends with its check box"
        );
        assert_eq!(
            list_row(&group, "<b>b").tooltip_text().as_deref(),
            Some("?~/<b>b.glsl")
        );
        let animation = row_titled::<adw::ComboRow>(&group, "Shaders animation");
        assert!(!animation.uses_markup());
        for tip in ["Open shader folder", "Reload shaders"] {
            let button = button_labelled(&group, tip);
            assert!(button.label().is_none(), "{tip}: an icon button");
            assert!(button.has_css_class("flat"), "{tip}: flat");
        }

        *status.files.borrow_mut() = vec![
            FileStatus::Ready,
            FileStatus::Failed {
                first: "b.glsl:12: error: x".into(),
                more: vec!["b.glsl:13: error: y".into()],
            },
        ];
        status.changed("work");
        assert_eq!(status_of(&list_row(&group, "Crt")), "Ready");
        assert_eq!(
            description_of(&group, "Crt"),
            "Old screen glow",
            "the status sits on the right; the description stays"
        );
        let failed = list_row(&group, "<b>b");
        assert_eq!(status_of(&failed), "b.glsl:12: error: x");
        assert_eq!(
            failed.tooltip_text().as_deref(),
            Some("?~/<b>b.glsl\nb.glsl:13: error: y")
        );

        // Reload: a new generation and a fresh read of the library.
        library.names.borrow_mut().push("bloom".into());
        let reads = library.listings.get();
        let reload = button_labelled(&group, "Reload shaders");
        assert!(reload.is_sensitive(), "nothing pending");
        reload.emit_clicked();
        assert_eq!(*status.reloads.borrow(), ["work"]);
        assert_eq!(library.listings.get(), reads + 1);
        assert_eq!(
            listed(&group)[2..]
                .iter()
                .map(|r| r.0.as_str())
                .collect::<Vec<_>>(),
            ["<i>x", "Bloom", "CRT", "Vhs"]
        );

        // Re-importing a ticked shader is no edit.
        library
            .answers
            .borrow_mut()
            .push_back(Ok(Imported::AlreadyThere("crt".into())));
        import_row(&group);
        assert!(!draft.dirty.get(), "a no-op import leaves the draft clean");
        assert!(reload.is_sensitive());
        library.imports.borrow_mut().clear();

        // Ticking appends to the ticked group.
        check_of(&list_row(&group, "Vhs"))
            .expect("a check box")
            .set_active(true);
        assert!(draft.dirty.get(), "an edit enables Apply");
        assert!(!reload.is_sensitive(), "insensitive with unapplied edits");
        assert_eq!(
            listed(&group)[..3],
            [
                row("Crt", true, "Ready"),
                row("<b>b", true, "b.glsl:12: error: x"),
                row("Vhs", true, "Not applied yet"),
            ]
        );
        assert!(has_handle(&list_row(&group, "Vhs")));

        // Keyboard reorder: Alt+Up moves vhs above the path entry, focus follows.
        assert!(list_row(&group, "Vhs").grab_focus());
        assert!(alt_key(&list_row(&group, "Vhs"), gdk4::Key::Up));
        assert_eq!(
            entries_of(&draft, "work"),
            [entry("crt"), entry("vhs"), entry("?~/<b>b.glsl")]
        );
        assert!(
            list_row(&group, "Vhs").has_focus(),
            "the moved row keeps the focus"
        );
        assert!(
            !alt_key(&list_row(&group, "Crt"), gdk4::Key::Up),
            "the first row cannot go up"
        );
        assert!(alt_key(&list_row(&group, "Crt"), gdk4::Key::Down));
        assert_eq!(
            entries_of(&draft, "work"),
            [entry("vhs"), entry("crt"), entry("?~/<b>b.glsl")]
        );
        assert!(
            controller::<gtk4::EventControllerKey>(&list_row(&group, "Bloom")).is_none(),
            "unticked rows do not move"
        );

        // Drag: dropping the handle of row 2 onto row 0 moves it to the top.
        let payload = drag_payload(&list_row(&group, "<b>b"));
        assert!(drop_onto(&list_row(&group, "Vhs"), payload));
        assert_eq!(
            entries_of(&draft, "work"),
            [entry("?~/<b>b.glsl"), entry("vhs"), entry("crt")]
        );

        // Drops from anywhere else are refused: a bare number, another list's payload.
        let before = entries_of(&draft, "work");
        assert!(!drop_onto(&list_row(&group, "Vhs"), 2u32.to_value()));
        let foreign = ShaderDrag {
            list: u64::MAX,
            from: 2,
            entry: entry("crt"),
        };
        assert!(!drop_onto(&list_row(&group, "Vhs"), foreign.to_value()));
        assert_eq!(entries_of(&draft, "work"), before, "nothing moved");

        // Unticking drops crt back into the alphabetical part; a path entry just goes.
        check_of(&list_row(&group, "Crt"))
            .expect("a check box")
            .set_active(false);
        check_of(&list_row(&group, "<b>b"))
            .expect("a check box")
            .set_active(false);
        assert_eq!(entries_of(&draft, "work"), [entry("vhs")]);
        assert_eq!(
            listed(&group),
            [
                row("Vhs", true, "Not applied yet"),
                row("<i>x", false, ""),
                row("Bloom", false, ""),
                row("CRT", false, ""),
                row("Crt", false, ""),
            ]
        );

        // Import: an existing name asks first; agreeing replaces it and ticks it.
        library
            .answers
            .borrow_mut()
            .push_back(Err(ImportError::Exists("new".into())));
        library.agree.set(true);
        import_row(&group);
        assert_eq!(*library.asked.borrow(), ["new"]);
        assert_eq!(
            *library.imports.borrow(),
            [
                (PathBuf::from("/src/new.glsl"), false),
                (PathBuf::from("/src/new.glsl"), true)
            ]
        );
        assert_eq!(entries_of(&draft, "work"), [entry("vhs"), entry("new")]);
        assert_eq!(listed(&group)[1], row("New", true, "Not applied yet"));
        // A refused file says why, as text, in the note.
        library
            .answers
            .borrow_mut()
            .push_back(Err(ImportError::Load(
                crate::shader_loader::LoadError::NotRegular("device"),
            )));
        import_row(&group);
        assert!(shown_texts(&group)
            .iter()
            .any(|t| t == "Import failed: not a regular file (device)"));

        // Open shader folder: an error shows in the note; success clears it.
        *library.open_error.borrow_mut() = Some(OpenFolderError::Io("no xdg-open".into()));
        button_labelled(&group, "Open shader folder").emit_clicked();
        assert!(shown_texts(&group)
            .iter()
            .any(|t| t == "Could not open the folder: no xdg-open"));
        *library.open_error.borrow_mut() = None;
        button_labelled(&group, "Open shader folder").emit_clicked();
        assert_eq!(library.opened.get(), 2);
        assert!(!shown_texts(&group)
            .iter()
            .any(|t| t.starts_with("Could not")));

        animation.set_selected(2);
        let stored = draft.config.borrow().profiles["work"].clone();
        assert_eq!(stored.custom_shaders, [entry("vhs"), entry("new")]);
        assert_eq!(stored.custom_shader_animation, ShaderAnimation::Always);

        draft.commit(&app);
        // The write is debounced by 500 ms.
        wait_for("the shaders on disk", || {
            std::fs::read_to_string(&config_file)
                .ok()
                .and_then(|text| text.parse::<toml::Table>().ok())
                .is_some_and(|saved| {
                    saved["profiles"]
                        .get("work")
                        .and_then(|w| w.get("custom_shaders"))
                        == Some(&toml::Value::Array(vec!["vhs".into(), "new".into()]))
                })
        });
        let saved: toml::Table = std::fs::read_to_string(&config_file)
            .expect("config written")
            .parse()
            .expect("valid TOML");
        let work = saved["profiles"]["work"].as_table().expect("work");
        assert_eq!(
            work["custom_shaders"],
            toml::Value::Array(vec!["vhs".into(), "new".into()])
        );
        assert_eq!(work["custom_shader_animation"].as_str(), Some("always"));
        assert!(reload.is_sensitive(), "applied: Reload is back");

        // A drop onto itself is no edit; unticked rows take no drops.
        let payload = drag_payload(&list_row(&group, "Vhs"));
        assert!(!drop_onto(&list_row(&group, "Vhs"), payload));
        assert!(
            !draft.dirty.get(),
            "dropping a row onto itself leaves the draft clean"
        );
        assert!(
            controller::<gtk4::DropTarget>(&list_row(&group, "Bloom")).is_none(),
            "unticked rows are no drop targets"
        );

        // A library re-read between drag start and drop still moves the dragged entry.
        let payload = drag_payload(&list_row(&group, "New"));
        button_labelled(&group, "Reload shaders").emit_clicked();
        assert!(drop_onto(&list_row(&group, "Vhs"), payload));
        assert_eq!(entries_of(&draft, "work"), [entry("new"), entry("vhs")]);
        // The chain moved since the drag began: the dragged entry is found again by value.
        check_of(&list_row(&group, "Bloom"))
            .expect("a check box")
            .set_active(true);
        let payload = drag_payload(&list_row(&group, "Bloom"));
        check_of(&list_row(&group, "New"))
            .expect("a check box")
            .set_active(false);
        assert_eq!(entries_of(&draft, "work"), [entry("vhs"), entry("bloom")]);
        assert!(drop_onto(&list_row(&group, "Vhs"), payload));
        assert_eq!(entries_of(&draft, "work"), [entry("bloom"), entry("vhs")]);
        // An entry gone since the drag began: the drop does nothing.
        let payload = drag_payload(&list_row(&group, "Vhs"));
        check_of(&list_row(&group, "Vhs"))
            .expect("a check box")
            .set_active(false);
        assert!(!drop_onto(&list_row(&group, "Bloom"), payload));
        assert_eq!(entries_of(&draft, "work"), [entry("bloom")]);

        // Keyboard focus survives every rebuild: ticking with the focused check box (as Space
        // does) leaves the focus on that shader's check box, a status update does not move
        // it, and neither does unticking.
        let crt = check_of(&list_row(&group, "Crt")).expect("a check box");
        assert!(crt.grab_focus());
        assert!(crt.activate(), "toggled as by Space");
        assert_eq!(entries_of(&draft, "work"), [entry("bloom"), entry("crt")]);
        let ticked = check_of(&list_row(&group, "Crt")).expect("a check box");
        assert!(ticked.is_active());
        assert!(
            ticked.has_focus(),
            "the focus followed crt into the ticked group"
        );
        *status.files.borrow_mut() = vec![FileStatus::Ready];
        status.changed("work");
        assert!(
            ticked.has_focus(),
            "a status update keeps the very same check box focused"
        );
        assert!(ticked.parent().is_some(), "updated in place, not rebuilt");
        assert!(ticked.activate(), "untick as by Space");
        let unticked = check_of(&list_row(&group, "Crt")).expect("a check box");
        assert!(!unticked.is_active());
        assert!(unticked.has_focus(), "the focus followed crt back down");

        // Descriptions read on Reload arrive later and fill in without moving the focus.
        library.hold.set(true);
        library
            .described
            .borrow_mut()
            .insert("crt".to_owned(), "Rewritten header".to_owned());
        let asked = library.describes.get();
        button_labelled(&group, "Reload shaders").emit_clicked();
        assert!(
            library.describes.get() > asked,
            "Reload reads the descriptions again"
        );
        assert!(unticked.has_focus());
        library.deliver();
        library.hold.set(false);
        assert_eq!(description_of(&group, "Crt"), "Rewritten header");
        assert!(unticked.has_focus(), "filled in place: the focus stays");

        // A rebuild while Import… has the focus leaves it there.
        let import = descendants(group.upcast_ref())
            .into_iter()
            .find(|w| w.widget_name() == IMPORT_ROW_NAME)
            .expect("the Import row");
        assert!(import.grab_focus());
        library.names.borrow_mut().push("aurora".into());
        button_labelled(&group, "Reload shaders").emit_clicked();
        assert!(
            list_rows(&group).iter().any(|r| r.title() == "Aurora"),
            "rebuilt with the new shader"
        );
        assert!(import.has_focus(), "the focus stays on Import…");

        // A full chain: the file is imported, the chain left alone, and the note says why;
        // unticked boxes cannot tick.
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
        *full_library.names.borrow_mut() = vec!["zz".into()];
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
        wait_mapped(&full_window);
        assert!(
            !check_of(&list_row(&full_group, "Zz"))
                .expect("a check box")
                .is_sensitive(),
            "16 ticked: no room"
        );
        import_row(&full_group);
        assert_eq!(full_library.imports.borrow().len(), 1, "still imported");
        assert!(!full_draft.dirty.get(), "the chain is unchanged");
        assert!(shown_texts(&full_group)
            .iter()
            .any(|t| t == "Imported new; not added: the chain already holds 16 shaders"));
        full_window.close();

        // Markup in names, paths and errors stays text everywhere.
        let tricky = vec![entry("<b>x"), entry("/p/a&b.glsl")];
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
        // "~bad" breaks the name rules: listed by the fake, but never a row nor counted.
        *tricky_library.names.borrow_mut() = ["<b>x", "<u>y</u>", "z\u{202E}\u{7}", "~bad"]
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
        wait_mapped(&tricky_window);
        assert_eq!(
            row_titled::<adw::ExpanderRow>(&tricky_group, "Shaders list")
                .property::<String>("subtitle"),
            "2 active · 2 available",
            "an unusable name is not counted"
        );
        let shown = shown_texts(&tricky_group);
        for text in ["<b>x", "<b>x:1: error: <i>", "A&b", "<u>y</u>", "Z"] {
            assert!(
                shown.iter().any(|s| s == text),
                "{text:?} not shown as text: {shown:?}"
            );
        }
        for widget in descendants(tricky_group.upcast_ref()) {
            if let Some(row) = widget.downcast_ref::<adw::PreferencesRow>() {
                assert!(!row.uses_markup(), "{:?} uses markup", row.title());
            }
        }

        // An empty library shows one placeholder row.
        let empty_group = build_group_with(
            &tililix_core::Profile::default(),
            &Rc::new(RefCell::new("work".to_string())),
            &super::super::DraftState::new(tililix_core::Config::default()),
            Rc::new(FakeStatus::default()),
            Rc::new(|_: &str| None),
            Rc::new(FakeLibrary::default()),
        );
        let empty_window = gtk4::Window::new();
        empty_window.set_child(Some(&empty_group));
        empty_window.present();
        wait_mapped(&empty_window);
        assert_eq!(
            row_titled::<adw::ExpanderRow>(&empty_group, "Shaders list")
                .property::<String>("subtitle"),
            "No shaders yet"
        );
        assert_eq!(
            listed(&empty_group),
            [(
                "No shaders yet. Import a .glsl file or drop it into the shader folder.".to_owned(),
                None,
                String::new()
            )]
        );

        empty_window.close();
        tricky_window.close();
        window.close();
        let _ = std::fs::remove_dir_all(&home);
    }

    /// With the real library on disk, descriptions come from the files' header comments, and a
    /// FIFO or a device in the library is never opened: if one were, the whole batch would
    /// block and no description would ever arrive.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh shader_descriptions_from_disk"]
    fn shader_descriptions_from_disk() {
        crate::test_display::init_test_display();
        libadwaita::init().expect("adw init");
        let home =
            std::env::temp_dir().join(format!("tililix-prefs-describe-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        std::env::set_var("XDG_CONFIG_HOME", &home);
        let shaders = crate::shader_library::library_dir();
        assert!(shaders.starts_with(&home));
        std::fs::create_dir_all(&shaders).expect("library");
        std::fs::write(
            shaders.join("cursor_tail.glsl"),
            "// A comet tail behind the cursor\nvoid mainImage() {}\n",
        )
        .expect("write");
        let made = std::process::Command::new("mkfifo")
            .arg(shaders.join("pipe.glsl"))
            .status()
            .expect("run mkfifo");
        assert!(made.success());
        std::os::unix::fs::symlink("/dev/zero", shaders.join("zero.glsl")).expect("symlink");

        let mut config = tililix_core::Config::default();
        let profile = tililix_core::Profile {
            custom_shaders: vec![entry("pipe"), entry("zero"), entry("cursor_tail")],
            ..Default::default()
        };
        config
            .add_profile("fx".to_string(), profile.clone())
            .expect("a fresh name");
        let draft = super::super::DraftState::new(config);
        let group = build_group_with(
            &profile,
            &Rc::new(RefCell::new("fx".to_string())),
            &draft,
            Rc::new(NoShaderStatus),
            Rc::new(|_: &str| None),
            Rc::new(DiskLibrary),
        );
        let window = gtk4::Window::new();
        window.set_child(Some(&group));
        window.present();
        wait_for("the descriptions", || {
            !description_of(&group, "Cursor tail").is_empty()
        });
        assert_eq!(
            description_of(&group, "Cursor tail"),
            "A comet tail behind the cursor"
        );
        assert_eq!(description_of(&group, "Pipe"), "", "a FIFO is never read");
        assert_eq!(description_of(&group, "Zero"), "", "a device is never read");
        assert_eq!(
            listed(&group)
                .iter()
                .map(|r| r.0.as_str())
                .collect::<Vec<_>>(),
            ["Pipe", "Zero", "Cursor tail"],
            "the special files are not listed, only ticked by hand"
        );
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
