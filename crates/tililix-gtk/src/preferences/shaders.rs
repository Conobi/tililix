//! The profile editor's "Shaders" group: the profile's custom shader files in
//! order, the animation mode and "Reload Shaders". Edits go to the draft until
//! Apply; file statuses come from the running app through
//! [`ShaderStatusSource`] and describe the applied profile. The editor never
//! touches GL or the loader, and accepts a shader path only from its file
//! dialog.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use gtk4::prelude::*;
use libadwaita as adw;
use libadwaita::prelude::*;
use tililix_core::config::shader_entry_text;
use tililix_core::profile::MAX_SHADERS;
use tililix_core::{ShaderAnimation, ShaderPath};
use tililix_render::text::display_safe;

use super::{profile_editor, DraftState, ProfileEdit};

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

/// The row title: the file name, or the whole entry when it has none; without control or
/// bidi characters (a file name may hold any).
fn file_title(entry: &ShaderPath) -> String {
    let title = Path::new(&entry.raw)
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| entry.raw.clone());
    display_safe(&title)
}

/// How a picked file is stored: `~/…` under `home`, else absolute. `None` when the path
/// cannot be an entry (relative, not UTF-8, too long).
fn stored_entry(chosen: &Path, home: Option<&Path>) -> Option<ShaderPath> {
    if !chosen.is_absolute() {
        return None;
    }
    let under_home = home
        .filter(|h| !h.as_os_str().is_empty())
        .and_then(|h| chosen.strip_prefix(h).ok())
        .filter(|rest| !rest.as_os_str().is_empty());
    let text = match under_home {
        Some(rest) => format!("~/{}", rest.to_str()?),
        None => chosen.to_str()?.to_owned(),
    };
    ShaderPath::parse(&text).ok()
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

/// Draft and failed rows, whose subtitle is not the entry, show it in the tooltip. The entry
/// is shown without control or bidi characters; failure lines arrive already cleaned.
fn row_text(entry: &ShaderPath, state: &RowState) -> RowText {
    let written = display_safe(&shader_entry_text(entry));
    let plain = |icon| RowText {
        subtitle: written.clone(),
        tooltip: None,
        icon,
    };
    match state {
        RowState::NotApplied => RowText {
            subtitle: "Not applied yet".to_owned(),
            tooltip: Some(written.clone()),
            icon: None,
        },
        RowState::Unknown => plain(None),
        RowState::Status(FileStatus::Pending) => {
            plain(Some(("content-loading-symbolic", "Compiling")))
        }
        RowState::Status(FileStatus::Ready) => plain(Some(("emblem-ok-symbolic", "Ready"))),
        RowState::Status(FileStatus::Skipped) => plain(Some((
            "action-unavailable-symbolic",
            "Skipped: file not found",
        ))),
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

/// Opens a file chooser over `anchor`'s window and hands the chosen path on.
type FilePicker = Rc<dyn Fn(&gtk4::Widget, Box<dyn FnOnce(PathBuf)>)>;

/// The applied profile's shader list; `None` when no profile of that name is applied.
type AppliedShaders = Rc<dyn Fn(&str) -> Option<Vec<ShaderPath>>>;

/// The "Shaders" group: expander, file rows, Add Shader…, Animation combo, Reload Shaders.
/// Edits go to the draft until Apply.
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
        Rc::new(pick_with_dialog),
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

/// Opens the "Add Shader" file dialog over `anchor`'s window.
fn pick_with_dialog(anchor: &gtk4::Widget, chosen: Box<dyn FnOnce(PathBuf)>) {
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
        .title("Add Shader")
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

/// [`build_shaders_group`] with its app-facing parts injected.
fn build_group_with(
    profile: &tililix_core::Profile,
    current_name: &Rc<RefCell<String>>,
    draft: &Rc<DraftState>,
    status: ShaderStatus,
    applied: AppliedShaders,
    pick: FilePicker,
) -> adw::PreferencesGroup {
    let group = adw::PreferencesGroup::builder().title("Shaders").build();
    let expander = adw::ExpanderRow::builder()
        .title("Custom Shaders")
        .expanded(false)
        // The subtitle names a file ("Failed: <file>"): text, never markup.
        .use_markup(false)
        .build();
    let reload = gtk4::Button::builder()
        .label("Reload Shaders")
        .valign(gtk4::Align::Center)
        .build();
    expander.add_suffix(&reload);
    let add_row = adw::ActionRow::builder()
        .title("Add Shader…")
        .activatable(true)
        .use_markup(false)
        .build();
    add_row.add_prefix(&gtk4::Image::from_icon_name("list-add-symbolic"));
    expander.add_row(&add_row);

    let rows = Rc::new(ShaderRows {
        expander: expander.downgrade(),
        add_row: add_row.downgrade(),
        reload: reload.downgrade(),
        shown: RefCell::default(),
        current_name: Rc::clone(current_name),
        draft: Rc::clone(draft),
        status: Rc::clone(&status),
        applied,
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
        let rows = Rc::clone(&rows);
        add_row.connect_activated(move |row| {
            let rows = Rc::clone(&rows);
            pick(
                row.upcast_ref(),
                Box::new(
                    move |path| match stored_entry(&path, Some(glib::home_dir().as_path())) {
                        Some(entry) => rows.change(move |list| {
                            if list.len() < MAX_SHADERS {
                                list.push(entry.clone());
                            }
                        }),
                        None => log::warn!(
                        "shader file not added: its path is not UTF-8 or longer than 4096 bytes"
                    ),
                    },
                ),
            );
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

/// The group's live part: rebuilds the file rows from the draft, the applied list and the
/// statuses. Holds widgets weakly, so the group owns it and not the other way round.
struct ShaderRows {
    expander: glib::WeakRef<adw::ExpanderRow>,
    add_row: glib::WeakRef<adw::ActionRow>,
    reload: glib::WeakRef<gtk4::Button>,
    /// The file rows now in the expander.
    shown: RefCell<Vec<gtk4::Widget>>,
    current_name: Rc<RefCell<String>>,
    draft: Rc<DraftState>,
    status: ShaderStatus,
    applied: AppliedShaders,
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

    /// Rebuilds the file rows, the expander subtitle and the buttons' sensitivity.
    fn refresh(self: &Rc<Self>) {
        let (Some(expander), Some(add_row), Some(reload)) = (
            self.expander.upgrade(),
            self.add_row.upgrade(),
            self.reload.upgrade(),
        ) else {
            return;
        };
        for row in self.shown.take() {
            expander.remove(&row);
        }
        expander.remove(&add_row);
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
        add_row.set_sensitive(entries.len() < MAX_SHADERS);
        reload.set_sensitive(!self.draft.dirty.get());
    }

    /// One file row: name, path or status, status icon, move and remove buttons.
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

    /// A flat icon button of a file row that applies `change` to the draft list.
    fn row_button(
        self: &Rc<Self>,
        icon: &str,
        label: &str,
        sensitive: bool,
        change: impl Fn(&mut Vec<ShaderPath>) + 'static,
    ) -> gtk4::Button {
        let button = gtk4::Button::from_icon_name(icon);
        button.add_css_class("flat");
        button.set_valign(gtk4::Align::Center);
        button.set_tooltip_text(Some(label));
        button.update_property(&[gtk4::accessible::Property::Label(label)]);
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
    use std::ffi::OsString;
    use std::os::unix::ffi::OsStringExt;

    /// A shader entry the tests know to be valid.
    fn entry(text: &str) -> ShaderPath {
        ShaderPath::parse(text).expect("a valid entry")
    }

    #[test]
    fn a_picked_file_is_stored_under_home_or_absolute() {
        let home = Path::new("/h/ann");
        assert_eq!(
            stored_entry(Path::new("/h/ann/s/crt.glsl"), Some(home)),
            Some(entry("~/s/crt.glsl"))
        );
        assert_eq!(
            stored_entry(Path::new("/opt/s/crt.glsl"), Some(home)),
            Some(entry("/opt/s/crt.glsl"))
        );
        assert_eq!(
            stored_entry(Path::new("/h/annex/crt.glsl"), Some(home)),
            Some(entry("/h/annex/crt.glsl")),
            "a sibling sharing the prefix is not under home"
        );
        assert_eq!(
            stored_entry(Path::new("/h/ann/crt.glsl"), None),
            Some(entry("/h/ann/crt.glsl"))
        );
        assert_eq!(stored_entry(Path::new("relative.glsl"), Some(home)), None);
        let not_utf8 = PathBuf::from(OsString::from_vec(b"/opt/\xff.glsl".to_vec()));
        assert_eq!(stored_entry(&not_utf8, Some(home)), None);
        let long = Path::new("/").join("a".repeat(4096));
        assert_eq!(stored_entry(&long, Some(home)), None, "too long");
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
            "Failed: crt.glsl"
        );
        assert_eq!(
            file_title(&entry("~")),
            "~",
            "no file name: the entry itself"
        );
    }

    #[test]
    fn row_text_shows_the_entry_or_the_status() {
        let b = entry("?~/s/b.glsl");
        assert_eq!(
            row_text(&b, &RowState::Unknown),
            RowText {
                subtitle: "?~/s/b.glsl".into(),
                tooltip: None,
                icon: None
            }
        );
        assert_eq!(
            row_text(&b, &RowState::NotApplied),
            RowText {
                subtitle: "Not applied yet".into(),
                tooltip: Some("?~/s/b.glsl".into()),
                icon: None
            }
        );
        let status = |s| row_text(&b, &RowState::Status(s)).icon;
        assert_eq!(
            status(FileStatus::Pending),
            Some(("content-loading-symbolic", "Compiling"))
        );
        assert_eq!(
            status(FileStatus::Ready),
            Some(("emblem-ok-symbolic", "Ready"))
        );
        assert_eq!(
            status(FileStatus::Skipped),
            Some(("action-unavailable-symbolic", "Skipped: file not found"))
        );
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
        let alone = FileStatus::Failed {
            first: "x".into(),
            more: vec![],
        };
        assert_eq!(
            row_text(&b, &RowState::Status(alone)).tooltip.as_deref(),
            Some("?~/s/b.glsl")
        );
    }

    /// Adversary: an entry whose file name carries a bidi override, a C0 byte and an escape
    /// sequence is shown without them in titles, subtitles and tooltips.
    #[test]
    fn hostile_entries_are_shown_without_controls_or_bidi_overrides() {
        let clean = |text: &str| !text.chars().any(|c| c.is_control() || c == '\u{202E}');
        let hostile = entry("~/s/ev\u{202E}il\u{7}\u{1b}[2J.glsl");
        assert_eq!(file_title(&hostile), "evil[2J.glsl");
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
        assert_eq!(subtitle, "Failed: evil[2J.glsl");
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

    /// The group lists the applied files with their statuses, follows status
    /// changes, reloads only without pending edits, edits the draft (add,
    /// reorder, remove, animation) and Apply writes the TOML. File names are
    /// shown as text, never markup.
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
            custom_shaders: vec![entry("a.glsl"), entry("?~/<b>b.glsl")],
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
        let pick: FilePicker = Rc::new(|_: &gtk4::Widget, chosen: Box<dyn FnOnce(PathBuf)>| {
            chosen(PathBuf::from("/nonexistent-tililix/c.glsl"))
        });
        let name = Rc::new(RefCell::new("work".to_string()));
        let profile = draft.config.borrow().profiles["work"].clone();
        let group = build_group_with(&profile, &name, &draft, status.clone(), applied, pick);
        let window = gtk4::Window::new();
        window.set_child(Some(&group));
        window.present();
        pump(100);
        assert!(!draft.dirty.get(), "building the group edits nothing");

        let expander = row_titled::<adw::ExpanderRow>(&group, "Custom Shaders");
        assert!(!expander.is_expanded(), "collapsed");
        assert_eq!(expander.property::<String>("subtitle"), "2 shaders");
        let markup = row_titled::<adw::ActionRow>(&group, "<b>b.glsl");
        assert!(
            !markup.property::<bool>("use-markup"),
            "a file name is text, never markup"
        );
        assert_eq!(markup.subtitle().as_deref(), Some("?~/<b>b.glsl"));
        assert!(has_icon(&markup, "Compiling"));

        *status.files.borrow_mut() = vec![
            FileStatus::Ready,
            FileStatus::Failed {
                first: "b.glsl:12: error: x".into(),
                more: vec!["b.glsl:13: error: y".into()],
            },
        ];
        status.changed("work");
        assert_eq!(expander.property::<String>("subtitle"), "Failed: <b>b.glsl");
        let failed = row_titled::<adw::ActionRow>(&group, "<b>b.glsl");
        assert_eq!(failed.subtitle().as_deref(), Some("b.glsl:12: error: x"));
        assert_eq!(
            failed.tooltip_text().as_deref(),
            Some("?~/<b>b.glsl\nb.glsl:13: error: y")
        );
        assert!(has_icon(
            &row_titled::<adw::ActionRow>(&group, "a.glsl"),
            "Ready"
        ));

        let reload = button_labelled(&group, "Reload Shaders");
        assert!(reload.is_sensitive(), "nothing pending");
        reload.emit_clicked();
        assert_eq!(*status.reloads.borrow(), ["work"]);

        row_titled::<adw::ActionRow>(&group, "Add Shader…").emit_by_name::<()>("activated", &[]);
        assert!(draft.dirty.get(), "an edit enables Apply");
        assert!(!reload.is_sensitive(), "insensitive with unapplied edits");
        let added = row_titled::<adw::ActionRow>(&group, "c.glsl");
        assert_eq!(added.subtitle().as_deref(), Some("Not applied yet"));
        button_labelled(&added, "Move Up").emit_clicked();
        button_labelled(&row_titled::<adw::ActionRow>(&group, "a.glsl"), "Remove").emit_clicked();
        row_titled::<adw::ComboRow>(&group, "Animation").set_selected(2);
        let stored = draft.config.borrow().profiles["work"].clone();
        assert_eq!(
            stored.custom_shaders,
            [entry("/nonexistent-tililix/c.glsl"), entry("?~/<b>b.glsl")]
        );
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
            toml::Value::Array(vec![
                "/nonexistent-tililix/c.glsl".into(),
                "?~/<b>b.glsl".into()
            ])
        );
        assert_eq!(work["custom_shader_animation"].as_str(), Some("always"));
        assert!(reload.is_sensitive(), "applied: Reload is back");
        assert_ne!(
            row_titled::<adw::ActionRow>(&group, "c.glsl")
                .subtitle()
                .as_deref(),
            Some("Not applied yet"),
            "the applied list now holds it"
        );

        // Markup in a failed file's name and error stays text in every row, the
        // expander's subtitle included.
        let tricky = vec![entry("<b>x.glsl"), entry("a&b.glsl")];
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
                first: "<b>x.glsl:1: error: <i>".into(),
                more: vec![],
            },
            FileStatus::Ready,
        ];
        let applied_tricky: AppliedShaders = Rc::new(move |_: &str| Some(tricky.clone()));
        let tricky_group = build_group_with(
            &draft.config.borrow().profiles["tricky"].clone(),
            &Rc::new(RefCell::new("tricky".to_string())),
            &draft,
            tricky_status,
            applied_tricky,
            Rc::new(|_: &gtk4::Widget, _: Box<dyn FnOnce(PathBuf)>| {}),
        );
        let tricky_window = gtk4::Window::new();
        tricky_window.set_child(Some(&tricky_group));
        tricky_window.present();
        pump(100);
        let shown = shown_texts(&tricky_group);
        for text in [
            "Failed: <b>x.glsl",
            "<b>x.glsl",
            "<b>x.glsl:1: error: <i>",
            "a&b.glsl",
        ] {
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

        tricky_window.close();
        window.close();
        let _ = std::fs::remove_dir_all(&home);
    }
}
