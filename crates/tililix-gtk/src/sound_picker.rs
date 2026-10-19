//! The preferences row that picks a [`SoundChoice`]: silence, the desktop
//! bell (bell only), any event sound of the current sound theme, or a file
//! that passed the event-sound checks. Preview plays the selection at once,
//! whatever the user's sound switches say.

use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::{Rc, Weak};

use gtk4::prelude::*;
use libadwaita as adw;
use libadwaita::prelude::*;
use tililix_core::notify::sound_theme::{readable_name, ThemeSound};
use tililix_core::notify::{SoundChoice, SoundUse};
use tililix_i18n::{gettext, gettext_f, pgettext, Lang};

/// Names the file dialog offers; the content check decides in the end.
const FILE_SUFFIXES: [&str; 3] = ["oga", "ogg", "wav"];
const FILE_MIME_TYPES: [&str; 4] = [
    "audio/x-vorbis+ogg",
    "audio/ogg",
    "audio/x-wav",
    "audio/wav",
];

/// The current theme's event sounds, listed once and shared by every sound
/// row of a preferences dialog. Listed again only when the theme changes,
/// never when a row is rebuilt.
pub(crate) struct ThemeList {
    list: Box<dyn Fn() -> Vec<ThemeSound>>,
    sounds: RefCell<Rc<[ThemeSound]>>,
    rows: RefCell<Vec<Weak<Inner>>>,
    /// Stops following `gtk-sound-theme-name`; run on drop.
    unfollow: RefCell<Option<Box<dyn FnOnce()>>>,
}

impl ThemeList {
    /// Lists with `list` now; [`Self::relist`] lists again.
    pub(crate) fn new(list: impl Fn() -> Vec<ThemeSound> + 'static) -> Rc<Self> {
        let sounds = list().into();
        Rc::new(Self {
            list: Box::new(list),
            sounds: RefCell::new(sounds),
            rows: RefCell::default(),
            unfollow: RefCell::default(),
        })
    }

    /// The installed theme, listed again whenever `gtk-sound-theme-name`
    /// changes, for as long as the list lives.
    pub(crate) fn live() -> Rc<Self> {
        let themes = Self::new(crate::event_sound::theme_sounds);
        if let Some(settings) = gtk4::Settings::default() {
            let weak = Rc::downgrade(&themes);
            let handler = settings.connect_gtk_sound_theme_name_notify(move |_| {
                if let Some(themes) = weak.upgrade() {
                    themes.relist();
                }
            });
            *themes.unfollow.borrow_mut() = Some(Box::new(move || settings.disconnect(handler)));
        }
        themes
    }

    /// Lists the theme again and rebuilds every live row.
    pub(crate) fn relist(&self) {
        *self.sounds.borrow_mut() = (self.list)().into();
        let rows: Vec<Rc<Inner>> = {
            let mut rows = self.rows.borrow_mut();
            rows.retain(|r| r.strong_count() > 0);
            rows.iter().filter_map(Weak::upgrade).collect()
        };
        for row in rows {
            row.refresh();
        }
    }

    fn sounds(&self) -> Rc<[ThemeSound]> {
        Rc::clone(&self.sounds.borrow())
    }

    fn add_row(&self, row: &Rc<Inner>) {
        self.rows.borrow_mut().push(Rc::downgrade(row));
    }
}

impl Drop for ThemeList {
    fn drop(&mut self) {
        if let Some(unfollow) = self.unfollow.get_mut().take() {
            unfollow();
        }
    }
}

/// One line of the row's drop-down.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Entry {
    pub label: String,
    /// `None` only for "Choose File…" before any file was picked: selecting
    /// it opens the file dialog.
    pub choice: Option<SoundChoice>,
}

/// None, Desktop Bell (bell only), the theme's sounds, `current` when the
/// theme lacks it, then the file entry.
pub(crate) fn build_entries(
    usage: SoundUse,
    themes: &[ThemeSound],
    current: &SoundChoice,
    file: Option<&Path>,
) -> Vec<Entry> {
    let entry = |label: String, choice: Option<SoundChoice>| Entry { label, choice };
    let mut entries = vec![entry(
        // Translators: [option] Preferences › Sound combo. Plays no sound. Max 30 chars.
        gettext("None"),
        Some(SoundChoice::None),
    )];
    if usage == SoundUse::Bell {
        entries.push(entry(
            // Translators: [option] Preferences › Bell › Sound combo. The desktop's own bell sound. Max 30 chars.
            gettext("Desktop Bell"),
            Some(SoundChoice::DesktopBell),
        ));
    }
    entries.extend(
        themes
            .iter()
            .map(|t| entry(t.name.clone(), Some(SoundChoice::Theme(t.id.clone())))),
    );
    if let SoundChoice::Theme(id) = current {
        if !themes.iter().any(|t| &t.id == id) {
            let label = gettext_f(
                // Translators: [option] Preferences › Sound combo. A theme sound the current sound theme no longer has. {sound}: its name, e.g. `Message new instant`.
                "{sound} (not in current theme)",
                &[("sound", &crate::bidi::user_text(&readable_name(id)))],
            );
            entries.push(entry(label, Some(current.clone())));
        }
    }
    entries.push(match file {
        Some(path) => entry(
            // Translators: [option] Preferences › Sound combo. The sound file picked earlier; its path shows below. Max 30 chars.
            gettext("Custom File"),
            Some(SoundChoice::File(path.to_path_buf())),
        ),
        None => entry(
            // Translators: [option] Preferences › Sound combo. Opens a file dialog to pick a sound file. Max 30 chars.
            gettext("Choose File…"),
            None,
        ),
    });
    entries
}

/// Where `choice` sits among `entries`; the first entry when absent.
pub(crate) fn position(entries: &[Entry], choice: &SoundChoice) -> u32 {
    entries
        .iter()
        .position(|e| e.choice.as_ref() == Some(choice))
        .and_then(|i| u32::try_from(i).ok())
        .unwrap_or(0)
}

/// One sound row and the state behind it. The row's handlers own it; it
/// holds the row weakly, so nothing leaks when the dialog closes.
struct Inner {
    usage: SoundUse,
    themes: Rc<ThemeList>,
    on_change: Box<dyn Fn(SoundChoice)>,
    row: glib::WeakRef<adw::ComboRow>,
    preview: glib::WeakRef<gtk4::Button>,
    list: gtk4::StringList,
    entries: RefCell<Vec<Entry>>,
    choice: RefCell<SoundChoice>,
    /// The file last picked, kept while another entry is selected.
    file: RefCell<Option<PathBuf>>,
    /// Set while the model is rebuilt: the selection changes that causes
    /// are not edits.
    rebuilding: Cell<bool>,
}

impl Inner {
    /// Rebuilds the entries from the shared listing and reselects the
    /// current choice.
    fn refresh(self: &Rc<Self>) {
        let choice = self.choice.borrow().clone();
        let file = self.file.borrow().clone();
        let entries = build_entries(self.usage, &self.themes.sounds(), &choice, file.as_deref());
        let selected = position(&entries, &choice);
        let labels: Vec<String> = entries.iter().map(|e| e.label.clone()).collect();
        *self.entries.borrow_mut() = entries;
        self.rebuilding.set(true);
        let labels: Vec<&str> = labels.iter().map(String::as_str).collect();
        self.list.splice(0, self.list.n_items(), &labels);
        if let Some(row) = self.row.upgrade() {
            row.set_selected(selected);
        }
        self.rebuilding.set(false);
        self.show();
    }

    /// The subtitle and Preview for the current choice. A stored file is
    /// checked on the sound worker; a broken one says why once the answer
    /// is back, if it is still the choice.
    fn show(self: &Rc<Self>) {
        let choice = self.choice.borrow().clone();
        if let Some(row) = self.row.upgrade() {
            let subtitle = match &choice {
                SoundChoice::File(path) => path.display().to_string(),
                SoundChoice::None | SoundChoice::DesktopBell | SoundChoice::Theme(_) => {
                    String::new()
                }
            };
            row.set_subtitle(&subtitle);
        }
        if let Some(preview) = self.preview.upgrade() {
            preview.set_sensitive(choice != SoundChoice::None);
        }
        if let SoundChoice::File(path) = choice {
            let inner = Rc::clone(self);
            glib::spawn_future_local(async move {
                let Err(problem) = crate::event_sound::check_choice(path.clone()).await else {
                    return;
                };
                let still = matches!(&*inner.choice.borrow(), SoundChoice::File(p) if *p == path);
                if let (true, Some(row)) = (still, inner.row.upgrade()) {
                    row.set_subtitle(&refusal(&path, &problem));
                }
            });
        }
    }

    /// Stores `choice` and reports it if it changed. The caller shows it.
    fn choose(&self, choice: SoundChoice) {
        let changed = *self.choice.borrow() != choice;
        if changed {
            *self.choice.borrow_mut() = choice.clone();
            (self.on_change)(choice);
        }
    }

    fn on_selected(self: &Rc<Self>) {
        if self.rebuilding.get() {
            return;
        }
        let Some(row) = self.row.upgrade() else {
            return;
        };
        let index = row.selected() as usize;
        let picked = self.entries.borrow().get(index).map(|e| e.choice.clone());
        match picked {
            Some(Some(choice)) => {
                self.choose(choice);
                self.show();
            }
            // "Choose File…" with no file yet: ask for one.
            Some(None) => self.ask_for_file(),
            None => {}
        }
    }

    /// A file picked in the dialog, checked on the sound worker: kept and
    /// selected when it passes; otherwise the row returns to the stored
    /// choice and says why.
    fn pick_file(self: &Rc<Self>, path: PathBuf) {
        let inner = Rc::clone(self);
        glib::spawn_future_local(async move {
            match crate::event_sound::check_choice(path.clone()).await {
                Ok(_) => {
                    *inner.file.borrow_mut() = Some(path.clone());
                    inner.choose(SoundChoice::File(path));
                    inner.refresh();
                }
                Err(problem) => {
                    inner.refresh();
                    if let Some(row) = inner.row.upgrade() {
                        row.set_subtitle(&refusal(&path, &problem));
                    }
                }
            }
        });
    }

    fn ask_for_file(self: &Rc<Self>) {
        let filter = gtk4::FileFilter::new();
        // Translators: [option] Preferences › Sound file dialog › File type filter. Keep “Ogg Vorbis” and “WAV”: format names. Max 30 chars.
        filter.set_name(Some(&gettext("Ogg Vorbis or WAV")));
        for mime in FILE_MIME_TYPES {
            filter.add_mime_type(mime);
        }
        for suffix in FILE_SUFFIXES {
            filter.add_suffix(suffix);
        }
        let filters = gio::ListStore::new::<gtk4::FileFilter>();
        filters.append(&filter);
        let title = match self.usage {
            // Translators: [window-title] Sound file dialog. Picks the file a notification plays. Max 40 chars.
            SoundUse::Notification => gettext("Choose a Notification Sound"),
            // Translators: [window-title] Sound file dialog. Picks the file the terminal bell plays. Max 40 chars.
            SoundUse::Bell => gettext("Choose a Bell Sound"),
        };
        let dialog = gtk4::FileDialog::builder()
            .title(title)
            .modal(true)
            .filters(&filters)
            .default_filter(&filter)
            .build();
        let parent = self
            .row
            .upgrade()
            .and_then(|row| row.root())
            .and_downcast::<gtk4::Window>();
        let inner = Rc::clone(self);
        dialog.open(parent.as_ref(), gio::Cancellable::NONE, move |result| {
            match result.ok().and_then(|file| file.path()) {
                Some(path) => inner.pick_file(path),
                // Cancelled, or not a local file: back to the stored choice.
                None => inner.refresh(),
            }
        });
    }
}

/// A [`SoundChoice`] row with Preview and Choose File… buttons.
pub(crate) struct SoundPicker {
    row: adw::ComboRow,
    #[cfg(test)]
    inner: Rc<Inner>,
}

impl SoundPicker {
    /// A row titled `title` showing `current`. `on_change` gets each new
    /// choice; `themes` is shared with the dialog's other sound rows.
    pub(crate) fn new(
        title: &str,
        usage: SoundUse,
        current: &SoundChoice,
        themes: &Rc<ThemeList>,
        on_change: impl Fn(SoundChoice) + 'static,
    ) -> Self {
        let list = gtk4::StringList::new(&[]);
        let row = adw::ComboRow::builder()
            .title(title)
            .use_markup(false)
            .model(&list)
            .build();
        let preview = flat_button(
            "media-playback-start-symbolic",
            // Translators: [tooltip] Preferences › Sound row › Play button. Plays the selected sound once. Also the accessible name. Max 40 chars.
            &pgettext("sound-picker", "Preview"),
        );
        let choose = flat_button(
            "document-open-symbolic",
            // Translators: [tooltip] Preferences › Sound row › Open button. Opens a file dialog to pick a sound file. Also the accessible name. Max 40 chars.
            &pgettext("sound-picker", "Choose File…"),
        );
        row.add_suffix(&preview);
        row.add_suffix(&choose);
        let file = match current {
            SoundChoice::File(path) => Some(path.clone()),
            SoundChoice::None | SoundChoice::DesktopBell | SoundChoice::Theme(_) => None,
        };
        let inner = Rc::new(Inner {
            usage,
            themes: Rc::clone(themes),
            on_change: Box::new(on_change),
            row: row.downgrade(),
            preview: preview.downgrade(),
            list,
            entries: RefCell::default(),
            choice: RefCell::new(current.clone()),
            file: RefCell::new(file),
            rebuilding: Cell::new(false),
        });
        inner.refresh();
        {
            let inner = Rc::clone(&inner);
            row.connect_selected_notify(move |_| inner.on_selected());
        }
        {
            let inner = Rc::clone(&inner);
            choose.connect_clicked(move |_| inner.ask_for_file());
        }
        {
            let inner = Rc::clone(&inner);
            preview.connect_clicked(move |button| {
                let choice = inner.choice.borrow().clone();
                crate::event_sound::preview(&choice, button);
            });
        }
        themes.add_row(&inner);
        Self {
            row,
            #[cfg(test)]
            inner,
        }
    }

    pub(crate) fn row(&self) -> &adw::ComboRow {
        &self.row
    }

    /// What the file dialog does with a picked file.
    #[cfg(test)]
    pub(crate) fn pick_file(&self, path: PathBuf) {
        self.inner.pick_file(path);
    }
}

/// A flat icon button whose tooltip is also its accessible name.
fn flat_button(icon: &str, tooltip: &str) -> gtk4::Button {
    let button = gtk4::Button::builder()
        .icon_name(icon)
        .tooltip_text(tooltip)
        .valign(gtk4::Align::Center)
        .build();
    button.update_property(&[gtk4::accessible::Property::Label(tooltip)]);
    button.add_css_class("flat");
    button
}

/// The row's subtitle when the file at `path` is refused: the path, then why.
fn refusal(path: &Path, problem: &crate::event_sound::FileProblem) -> String {
    gettext_f(
        // Translators: [row-subtitle] Preferences › Sound row. The chosen file was refused. {path}: the file's path, e.g. `~/Music/ding.mp3`. {reason}: why, e.g. `MP3 isn't supported for event sounds — convert it to Ogg Vorbis or WAV`.
        "{path}: {reason}",
        &[
            ("path", &crate::bidi::user_text(&path.display().to_string())),
            ("reason", &problem.message(Lang::Ui)),
        ],
    )
}

#[cfg(test)]
pub(crate) mod test_rows {
    use gtk4::prelude::*;
    use libadwaita as adw;
    use libadwaita::prelude::*;

    /// The labels of a combo row's string list.
    pub(crate) fn labels(row: &adw::ComboRow) -> Vec<String> {
        let Some(model) = row.model().and_downcast::<gtk4::StringList>() else {
            return Vec::new();
        };
        (0..model.n_items())
            .filter_map(|i| model.string(i))
            .map(|s| s.to_string())
            .collect()
    }

    pub(crate) fn selected_label(row: &adw::ComboRow) -> String {
        labels(row)
            .get(row.selected() as usize)
            .cloned()
            .unwrap_or_default()
    }

    pub(crate) fn select_label(row: &adw::ComboRow, label: &str) {
        let index = labels(row)
            .iter()
            .position(|l| l == label)
            .unwrap_or_else(|| panic!("no entry {label:?} in {:?}", labels(row)));
        row.set_selected(u32::try_from(index).expect("few entries"));
    }

    /// Runs the default main context until `done` (a file check answered
    /// from the sound thread), at most 5 s.
    pub(crate) fn wait_for(what: &str, done: impl Fn() -> bool) {
        let context = glib::MainContext::default();
        let end = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while !done() {
            assert!(
                std::time::Instant::now() < end,
                "timed out waiting for {what}"
            );
            context.iteration(false);
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sound(id: &str, name: &str) -> ThemeSound {
        ThemeSound {
            id: id.into(),
            name: name.into(),
        }
    }

    fn labels(entries: Vec<Entry>) -> Vec<String> {
        entries.into_iter().map(|e| e.label).collect()
    }

    #[test]
    fn entries_offer_each_choice_for_their_use() {
        let themes = [sound("bell", "Bell"), sound("complete", "Complete")];
        assert_eq!(
            labels(build_entries(
                SoundUse::Notification,
                &themes,
                &SoundChoice::None,
                None
            )),
            ["None", "Bell", "Complete", "Choose File…"]
        );
        assert_eq!(
            labels(build_entries(
                SoundUse::Bell,
                &themes,
                &SoundChoice::DesktopBell,
                None
            )),
            ["None", "Desktop Bell", "Bell", "Complete", "Choose File…"]
        );
        let message = SoundChoice::Theme("message-new-instant".into());
        let missing = build_entries(SoundUse::Notification, &themes, &message, None);
        assert_eq!(
            missing[3],
            Entry {
                label: "Message new instant (not in current theme)".into(),
                choice: Some(message),
            }
        );
        let file = Path::new("/s/a.ogg");
        assert_eq!(
            build_entries(SoundUse::Bell, &[], &SoundChoice::None, Some(file)).last(),
            Some(&Entry {
                label: "Custom File".into(),
                choice: Some(SoundChoice::File(file.into()))
            })
        );
        assert_eq!(
            build_entries(SoundUse::Bell, &[], &SoundChoice::None, None)
                .last()
                .map(|e| e.choice.clone()),
            Some(None),
            "Choose File… opens the dialog"
        );
    }

    fn fixed_themes() -> Rc<ThemeList> {
        ThemeList::new(|| vec![sound("bell", "Bell"), sound("complete", "Complete")])
    }

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh sound_picker_rows_share_one_listing_per_theme"]
    fn sound_picker_rows_share_one_listing_per_theme() {
        use crate::event_sound::test_files::{id3_mp3, ogg_vorbis, TempDir};
        use test_rows::{labels, wait_for};
        crate::test_display::init_test_display();
        libadwaita::init().expect("adw init");
        let listed = Rc::new(Cell::new(0));
        let themes = {
            let listed = Rc::clone(&listed);
            ThemeList::new(move || {
                listed.set(listed.get() + 1);
                let mut sounds = vec![sound("bell", "Bell")];
                if listed.get() > 1 {
                    sounds.push(sound("complete", "Complete"));
                }
                sounds
            })
        };
        let picks = Rc::new(Cell::new(0));
        let picker = |usage| {
            let picks = Rc::clone(&picks);
            SoundPicker::new("Sound", usage, &SoundChoice::None, &themes, move |_| {
                picks.set(picks.get() + 1)
            })
        };
        let (notification, bell) = (picker(SoundUse::Notification), picker(SoundUse::Bell));
        assert_eq!(listed.get(), 1, "both rows share the first listing");

        let dir = TempDir::new();
        bell.pick_file(dir.write("ding.oga", &ogg_vorbis()));
        wait_for("the pick", || picks.get() == 1);
        bell.pick_file(dir.write("notif-msn.mp3", &id3_mp3()));
        wait_for("the refusal", || {
            bell.row().subtitle().is_some_and(|s| s.contains("MP3"))
        });
        assert_eq!(listed.get(), 1, "picks and refusals list nothing");

        themes.relist();
        assert_eq!(listed.get(), 2, "a theme change lists once for every row");
        for row in [notification.row(), bell.row()] {
            assert!(
                labels(row).iter().any(|l| l == "Complete"),
                "{:?}",
                labels(row)
            );
        }
    }

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh sound_picker_offers_every_choice_and_refuses_unsupported_files"]
    fn sound_picker_offers_every_choice_and_refuses_unsupported_files() {
        use crate::event_sound::test_files::{id3_mp3, ogg_vorbis, TempDir};
        use test_rows::{labels, select_label, selected_label, wait_for};
        crate::test_display::init_test_display();
        libadwaita::init().expect("adw init");
        let seen: Rc<RefCell<Vec<SoundChoice>>> = Rc::default();
        let picker = {
            let seen = Rc::clone(&seen);
            SoundPicker::new(
                "Sound",
                SoundUse::Bell,
                &SoundChoice::Theme("gone".into()),
                &fixed_themes(),
                move |choice| seen.borrow_mut().push(choice),
            )
        };
        let row = picker.row();
        assert_eq!(
            labels(row),
            [
                "None",
                "Desktop Bell",
                "Bell",
                "Complete",
                "Gone (not in current theme)",
                "Choose File…"
            ]
        );
        assert_eq!(selected_label(row), "Gone (not in current theme)");
        assert!(seen.borrow().is_empty(), "building the row reports nothing");

        select_label(row, "Bell");
        assert_eq!(*seen.borrow(), [SoundChoice::Theme("bell".into())]);

        let dir = TempDir::new();
        picker.pick_file(dir.write("notif-msn.mp3", &id3_mp3()));
        let refusal = "MP3 isn't supported for event sounds — convert it to Ogg Vorbis or WAV";
        wait_for("the refusal", || {
            row.subtitle().is_some_and(|s| s.ends_with(refusal))
        });
        assert_eq!(
            selected_label(row),
            "Bell",
            "the stored choice stays selected"
        );
        assert_eq!(seen.borrow().len(), 1, "a refused file is never stored");

        let bidi = dir.write("evil\u{202E}gpj.ogg", &ogg_vorbis());
        picker.pick_file(bidi);
        wait_for("the bidi refusal", || {
            row.subtitle()
                .is_some_and(|s| s.ends_with("too long or has control characters"))
        });
        assert_eq!(
            seen.borrow().len(),
            1,
            "a path the settings refuse is never stored"
        );

        let ding = dir.write("ding.oga", &ogg_vorbis());
        picker.pick_file(ding.clone());
        let picked = SoundChoice::File(ding.clone());
        wait_for("the pick", || seen.borrow().last() == Some(&picked));
        assert_eq!(selected_label(row), "Custom File");
        assert_eq!(row.subtitle().as_deref(), ding.to_str());
        select_label(row, "None");
        select_label(row, "Custom File");
        assert_eq!(
            seen.borrow().last(),
            Some(&SoundChoice::File(ding)),
            "the picked file is kept while another entry is selected"
        );
    }

    #[test]
    fn position_finds_the_choice_or_falls_back_to_the_first_entry() {
        let themes = [sound("bell", "Bell")];
        let entries = build_entries(
            SoundUse::Bell,
            &themes,
            &SoundChoice::None,
            Some(Path::new("/s/a.ogg")),
        );
        assert_eq!(position(&entries, &SoundChoice::DesktopBell), 1);
        assert_eq!(position(&entries, &SoundChoice::Theme("bell".into())), 2);
        assert_eq!(position(&entries, &SoundChoice::File("/s/a.ogg".into())), 3);
        assert_eq!(position(&entries, &SoundChoice::Theme("other".into())), 0);
    }
}
