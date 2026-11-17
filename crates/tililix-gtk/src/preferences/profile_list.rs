//! The Profiles page's profile groups: "Current" (the profile the opening
//! window's focused pane runs on, alone; left out while it is the only
//! profile) and "Profiles" (one row per profile
//! in the user's order: drag handle, default star, palette strip, chevron),
//! then "Add Profile". A drag of a list row's handle or Alt+Up/Down reorder
//! it; a move reaches the live config and the file at once, without touching
//! the draft's pending edits. The list rows are rebuilt in place from the
//! draft, so the groups, the "Add Profile" button and the page around them
//! stay.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gtk4::prelude::*;
use libadwaita as adw;
use libadwaita::prelude::*;
use tililix_i18n::{gettext, gettext_f, pgettext};

use super::DraftState;

/// What a drag of a profile row's handle carries: the list it left, its
/// index there and the profile's draft name, so a drop from another list (or
/// any other payload) is refused and a stale index is caught.
#[derive(Debug, Clone, PartialEq, glib::Boxed)]
#[boxed_type(name = "TililixProfileDrag")]
struct ProfileDrag {
    list: u64,
    from: usize,
    name: String,
}

/// Hands each profile list its own drag identity.
static NEXT_LIST_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

/// Adds to `page` the "Current" group (when the draft names a current
/// profile it still has, among others) and the "Profiles" group: a row per profile, then
/// `add_button`. Both groups are rebuilt from the draft whenever an editor
/// is popped, since it may have renamed its profile or applied the draft.
pub(super) fn add_profile_groups(
    page: &adw::PreferencesPage,
    add_button: &gtk4::Button,
    app: &crate::application::Application,
    draft: &Rc<DraftState>,
    nav: &adw::NavigationView,
    dialog: &adw::Dialog,
) {
    let group = adw::PreferencesGroup::builder()
        // Translators: [group-title] Preferences › Profiles. Heads the list of profiles. Max 40 chars.
        .title(glib::markup_escape_text(&gettext("Profiles")).as_str())
        // Translators: [group-description] Preferences › Profiles. Explains what a profile is. Max 80 chars.
        .description(glib::markup_escape_text(&gettext("Manage terminal presets.")).as_str())
        .build();
    let list = Rc::new(ProfileList {
        id: NEXT_LIST_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
        app: app.downgrade(),
        draft: Rc::clone(draft),
        nav: nav.downgrade(),
        dialog: dialog.downgrade(),
        page: page.downgrade(),
        group: group.downgrade(),
        add_button: add_button.downgrade(),
        rows: RefCell::default(),
        stars: RefCell::default(),
        current: RefCell::default(),
        editing_current: Cell::new(false),
    });
    page.add(&group);
    list.refresh();
    list.refresh_current();
    {
        let list = Rc::downgrade(&list);
        nav.connect_popped(move |_, editor| {
            if let Some(list) = list.upgrade() {
                list.refresh_after_editor(editor);
            }
        });
    }
    // The group owns the list; the list holds the widgets weakly.
    let owner = RefCell::new(Some(list));
    group.connect_destroy(move |_| {
        owner.take();
    });
}

/// The profile list's live part: builds the rows from the draft and acts on
/// them. Holds widgets weakly, so the group owns it and not the other way
/// round.
struct ProfileList {
    /// This list's identity in drag payloads (see [`ProfileDrag`]).
    id: u64,
    app: glib::WeakRef<crate::application::Application>,
    draft: Rc<DraftState>,
    nav: glib::WeakRef<adw::NavigationView>,
    dialog: glib::WeakRef<adw::Dialog>,
    page: glib::WeakRef<adw::PreferencesPage>,
    group: glib::WeakRef<adw::PreferencesGroup>,
    /// "Add Profile", kept after the rows.
    add_button: glib::WeakRef<gtk4::Button>,
    /// The profile rows on screen, in list order.
    rows: RefCell<Vec<adw::ActionRow>>,
    /// The list rows' stars, by draft profile name.
    stars: RefCell<Vec<(String, gtk4::Button)>>,
    /// The "Current" group, when shown; kept across rebuilds of the list.
    current: RefCell<Option<CurrentRow>>,
    /// The last editor was opened from the Current row, so the focus goes
    /// back there when it is popped.
    editing_current: Cell<bool>,
}

/// The "Current" group and its one row.
struct CurrentRow {
    /// The profile's draft name.
    name: String,
    group: adw::PreferencesGroup,
    row: adw::ActionRow,
    star: gtk4::Button,
}

impl ProfileList {
    /// Rebuilds the profile rows from the draft's order, "Add Profile" last;
    /// the keyboard focus stays on the profile whose row held it.
    fn refresh(self: &Rc<Self>) {
        let (Some(group), Some(add_button)) = (self.group.upgrade(), self.add_button.upgrade())
        else {
            return;
        };
        let focused = self.focused_row_name();
        for row in self.rows.take() {
            group.remove(&row);
        }
        if add_button.parent().is_some() {
            group.remove(&add_button);
        }
        self.stars.borrow_mut().clear();
        let config = self.draft.config.borrow().clone();
        // `ordered_profile_names` lists existing profiles only, so the index
        // of a row is the index `move_profile` takes.
        let rows: Vec<adw::ActionRow> = config
            .ordered_profile_names()
            .iter()
            .enumerate()
            .filter_map(|(index, name)| {
                Some(self.list_row(index, name, config.profiles.get(name)?, &config))
            })
            .collect();
        for row in &rows {
            group.add(row);
        }
        group.add(&add_button);
        if let Some(row) =
            focused.and_then(|name| rows.iter().find(|row| row.title() == name.as_str()))
        {
            row.grab_focus();
        }
        *self.rows.borrow_mut() = rows;
    }

    /// Rebuilds the "Current" group from the draft, above the list; leaves it
    /// out when [`Self::current_row`] has none.
    fn refresh_current(self: &Rc<Self>) {
        let (Some(page), Some(list_group)) = (self.page.upgrade(), self.group.upgrade()) else {
            return;
        };
        if let Some(old) = self.current.take() {
            page.remove(&old.group);
        }
        let Some(current) = self.current_row() else {
            return;
        };
        // A page only appends groups: put the list back below "Current".
        page.remove(&list_group);
        page.add(&current.group);
        page.add(&list_group);
        *self.current.borrow_mut() = Some(current);
    }

    /// Rebuilds both groups once `editor` is popped, then focuses the row it
    /// was opened from, found by the profile's name as the editor left it.
    fn refresh_after_editor(self: &Rc<Self>, editor: &adw::NavigationPage) {
        self.refresh_current();
        self.refresh();
        let name = editor.title();
        let current = self
            .current
            .borrow()
            .as_ref()
            .filter(|current| self.editing_current.get() && current.name == name.as_str())
            .map(|current| current.row.clone());
        let row = current.or_else(|| {
            self.rows
                .borrow()
                .iter()
                .find(|row| row.title() == name)
                .cloned()
        });
        // Deferred: the Back question pops the editor from its response, and
        // closing it afterwards gives the focus back to the editor's Back
        // button, which leaves with the editor.
        if let Some(row) = row.map(|row| row.downgrade()) {
            glib::idle_add_local_once(move || {
                if let Some(row) = row.upgrade() {
                    row.grab_focus();
                }
            });
        }
    }

    /// The profile whose list row holds the keyboard focus, if one does.
    fn focused_row_name(&self) -> Option<String> {
        let focus = self.group.upgrade()?.root()?.focus()?;
        self.rows
            .borrow()
            .iter()
            .find(|row| &focus == row.upcast_ref::<gtk4::Widget>() || focus.is_ancestor(*row))
            .map(|row| row.title().to_string())
    }

    /// Moves the list row at `from` by `delta` places; false when it cannot
    /// move that way.
    fn move_by(self: &Rc<Self>, from: usize, delta: isize) -> bool {
        let Some(to) = from.checked_add_signed(delta) else {
            return false;
        };
        if to >= self.rows.borrow().len() {
            return false;
        }
        self.move_to(from, to)
    }

    /// Moves the dragged profile onto the list row at `to`. Refused (false)
    /// when the payload left another list or its profile is gone; when the
    /// order changed since the drag began, the profile is found by name.
    fn drop_drag(self: &Rc<Self>, drag: &ProfileDrag, to: usize) -> bool {
        if drag.list != self.id {
            return false;
        }
        let names = self.draft.config.borrow().ordered_profile_names();
        let from = if names.get(drag.from) == Some(&drag.name) {
            Some(drag.from)
        } else {
            names.iter().position(|name| *name == drag.name)
        };
        from.is_some_and(|from| self.move_to(from, to))
    }

    /// Moves the profile at `from` to `to` in the draft's order, gives the
    /// live config the new order (see [`super::reorder_live_now`]) and
    /// rebuilds the rows. False, and nothing changes, on a no-op.
    fn move_to(self: &Rc<Self>, from: usize, to: usize) -> bool {
        if !self.draft.config.borrow_mut().move_profile(from, to) {
            return false;
        }
        if let Some(app) = self.app.upgrade() {
            super::reorder_live_now(&app, &self.draft);
        }
        self.refresh();
        true
    }

    /// The "Current" group: one row for the draft's current profile, with no
    /// handle, key moves or drop target (it is not part of the order). `None`
    /// when the draft names no current profile, no longer has it, or has no
    /// other profile (the list's only row would repeat it).
    fn current_row(self: &Rc<Self>) -> Option<CurrentRow> {
        let config = self.draft.config.borrow().clone();
        if config.profiles.len() < 2 {
            return None;
        }
        let name = self.draft.current_profile.borrow().clone()?;
        let profile = config.profiles.get(&name)?;
        let (row, star) = self.profile_row(&name, profile, &config, None, true);
        row.add_suffix(&chevron());
        let group = adw::PreferencesGroup::builder()
            // Translators: [group-title] Preferences › Profiles › Current group. Heads the row of the profile the focused pane uses. Max 40 chars.
            .title(glib::markup_escape_text(&pgettext("profiles", "Current")).as_str())
            .build();
        group.add(&row);
        Some(CurrentRow {
            name,
            group,
            row,
            star,
        })
    }

    /// A list row: [`Self::profile_row`] led by a drag handle, then the
    /// chevron; a drag of the handle, a drop on the row and Alt+Up/Down
    /// reorder it.
    fn list_row(
        self: &Rc<Self>,
        index: usize,
        name: &str,
        profile: &tililix_core::Profile,
        config: &tililix_core::Config,
    ) -> adw::ActionRow {
        let handle = gtk4::Image::from_icon_name("list-drag-handle-symbolic");
        let keys = format!(
            "{} / {}",
            crate::kbd::accel_label(gdk4::Key::Up, gdk4::ModifierType::ALT_MASK),
            crate::kbd::accel_label(gdk4::Key::Down, gdk4::ModifierType::ALT_MASK),
        );
        handle.set_tooltip_text(Some(&gettext_f(
            // Translators: [tooltip] Preferences › Profiles list › Drag handle. Drag the row to change the profile order, or use the keys. {keys}: the keyboard alternative, in GTK's key names, e.g. `Alt+Up / Alt+Down`. Max 60 chars.
            "Drag to reorder ({keys})",
            &[("keys", &keys)],
        )));
        handle.update_property(&[gtk4::accessible::Property::Label(&gettext(
            // Translators: [a11y-name] Preferences › Profiles list › Drag handle. Read by screen readers. Max 20 chars.
            "Reorder",
        ))]);
        handle.set_cursor_from_name(Some("grab"));
        let (row, star) = self.profile_row(name, profile, config, Some(&handle), false);
        self.stars.borrow_mut().push((name.to_string(), star));
        row.add_suffix(&chevron());

        let drag = gtk4::DragSource::new();
        drag.set_actions(gdk4::DragAction::MOVE);
        let payload = ProfileDrag {
            list: self.id,
            from: index,
            name: name.to_string(),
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

        let drop = gtk4::DropTarget::new(ProfileDrag::static_type(), gdk4::DragAction::MOVE);
        {
            let list = Rc::downgrade(self);
            drop.connect_drop(move |_, value, _, _| {
                let (Some(list), Ok(drag)) = (list.upgrade(), value.get::<ProfileDrag>()) else {
                    return false;
                };
                list.drop_drag(&drag, index)
            });
        }
        row.add_controller(drop);

        let keys = gtk4::EventControllerKey::new();
        {
            let list = Rc::downgrade(self);
            keys.connect_key_pressed(move |_, key, _, state| {
                let delta = match key {
                    gdk4::Key::Up => -1,
                    gdk4::Key::Down => 1,
                    _ => return glib::Propagation::Proceed,
                };
                let alt_only = state & gtk4::accelerator_get_default_mod_mask()
                    == gdk4::ModifierType::ALT_MASK;
                match list.upgrade() {
                    Some(list) if alt_only && list.move_by(index, delta) => glib::Propagation::Stop,
                    _ => glib::Propagation::Proceed,
                }
            });
        }
        row.add_controller(keys);
        row
    }

    /// A row for profile `name`: `lead` (the drag handle) then the default
    /// star as prefixes (the star is off until Apply for a profile only the
    /// draft has), the palette strip as first suffix; activating it opens the
    /// profile's editor (`in_current`: from the Current row). The caller adds
    /// the remaining suffixes.
    fn profile_row(
        self: &Rc<Self>,
        name: &str,
        profile: &tililix_core::Profile,
        config: &tililix_core::Config,
        lead: Option<&gtk4::Image>,
        in_current: bool,
    ) -> (adw::ActionRow, gtk4::Button) {
        let themes = self
            .app
            .upgrade()
            .map(|app| app.themes())
            .unwrap_or_default();
        let (scheme, _) =
            tililix_core::color_scheme::resolve_color_scheme(&profile.color_scheme, &themes);
        let row = adw::ActionRow::builder()
            .title(name)
            .subtitle(profile_subtitle(name, profile, &scheme.display_name).as_str())
            .use_markup(false)
            .activatable(true)
            .build();
        let star = gtk4::Button::new();
        star.add_css_class("flat");
        star.set_valign(gtk4::Align::Center);
        // The default is set live at once, so it needs a live profile.
        let live = self.app.upgrade().map(|app| app.config());
        star.set_sensitive(live.is_some_and(|live| {
            super::live_counterpart(&live, &self.draft.renames.borrow(), name).is_some()
        }));
        show_star(&star, name == config.default_profile);
        {
            let list = Rc::downgrade(self);
            let name = name.to_string();
            star.connect_clicked(move |_| {
                if let Some(list) = list.upgrade() {
                    list.star(&name);
                }
            });
        }
        // `add_prefix` prepends: the last prefix added is the leftmost.
        row.add_prefix(&star);
        if let Some(lead) = lead {
            row.add_prefix(lead);
        }
        row.add_suffix(&crate::theme_swatch::swatch(scheme));
        {
            let list = Rc::downgrade(self);
            let name = name.to_string();
            row.connect_activated(move |_| {
                if let Some(list) = list.upgrade() {
                    list.open_editor(&name, in_current);
                }
            });
        }
        (row, star)
    }

    /// Makes the profile the draft calls `name` the default (see
    /// [`super::set_default_now`]) and moves the filled star to it.
    fn star(&self, name: &str) {
        let Some(app) = self.app.upgrade() else {
            return;
        };
        if super::set_default_now(&app, &self.draft, name) {
            self.show_default(name);
        }
    }

    /// Fills the stars of `default` (list and Current row) and empties the
    /// others.
    fn show_default(&self, default: &str) {
        let mut stars = self.stars.borrow().clone();
        stars.extend(
            self.current
                .borrow()
                .as_ref()
                .map(|current| (current.name.clone(), current.star.clone())),
        );
        for (name, star) in &stars {
            show_star(star, name == default);
        }
    }

    /// Pushes the editor of the profile the draft calls `name`, opened from
    /// the Current row when `from_current`.
    fn open_editor(&self, name: &str, from_current: bool) {
        let (Some(app), Some(nav), Some(dialog)) = (
            self.app.upgrade(),
            self.nav.upgrade(),
            self.dialog.upgrade(),
        ) else {
            return;
        };
        self.editing_current.set(from_current);
        let config = self.draft.config.borrow().clone();
        let page = super::build_profile_editor(name, &config, &app, &self.draft, &nav, &dialog);
        nav.push(&page);
    }
}

/// Shows `star` filled for the default profile, empty for the others; an
/// insensitive star says why.
fn show_star(star: &gtk4::Button, is_default: bool) {
    if !star.is_sensitive() {
        star.set_icon_name("non-starred-symbolic");
        // Translators: [tooltip] Preferences › Profiles list › Star button, greyed out. A new profile must be applied before it can be the default. Max 60 chars.
        star.set_tooltip_text(Some(&gettext("Apply first to make this the default")));
    } else if is_default {
        star.set_icon_name("starred-symbolic");
        // Translators: [tooltip] Preferences › Profiles list › Star button. This profile is the default one. Max 40 chars.
        star.set_tooltip_text(Some(&gettext("Default profile")));
    } else {
        star.set_icon_name("non-starred-symbolic");
        // Translators: [tooltip] Preferences › Profiles list › Star button. Click to make this profile the default. Max 40 chars.
        star.set_tooltip_text(Some(&gettext("Set as default")));
    }
}

/// The trailing arrow that says activating the row opens the editor.
fn chevron() -> gtk4::Image {
    gtk4::Image::from_icon_name("go-next-symbolic")
}

/// The stored family and size, then `theme` (the theme's display name) when the theme's slug
/// is not the profile's own name. The family is shown as stored, without a catalogue lookup:
/// the list stays cheap to build. Config text loses its control and format characters (then
/// is bidi-isolated in a right-to-left UI); show the result as plain text.
fn profile_subtitle(name: &str, profile: &tililix_core::Profile, theme: &str) -> String {
    let user = crate::bidi::user_text;
    let font_info = gettext_f(
        // Translators: [row-subtitle] Preferences › Profiles list. The profile's font and size; pt abbreviates points, the font size unit: use your language's usual abbreviation. {family}: font family, e.g. `JetBrains Mono`. {size}: size in points, with up to two decimals, e.g. `10.5`. Max 60 chars.
        "{family} · {size} pt",
        &[
            ("family", &user(&profile.font_family)),
            ("size", &size_label(profile.font_size)),
        ],
    );
    if profile.color_scheme == name {
        font_info
    } else {
        gettext_f(
            // Translators: [row-subtitle] Preferences › Profiles list. The font, then the colour theme when it differs from the profile's name. {font}: the profile's font, e.g. `JetBrains Mono · 12 pt`. {scheme}: colour theme name, e.g. `Nord`.
            "{font} — {scheme}",
            &[("font", &font_info), ("scheme", &user(theme))],
        )
    }
}

/// `points` at the Size field's precision, without trailing zeros: 10, 10.5, 10.25.
fn size_label(points: f64) -> String {
    let digits = usize::try_from(super::SIZE_DIGITS).unwrap_or(2);
    let fixed = format!("{points:.digits$}");
    fixed.trim_end_matches('0').trim_end_matches('.').to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::preferences::show_preferences_from_draft;

    #[test]
    fn the_profile_subtitle_shows_the_size_as_stored() {
        let profile = |family: &str, size: f64| tililix_core::Profile {
            font_family: family.into(),
            font_size: size,
            color_scheme: "work".into(),
            ..tililix_core::Profile::default()
        };
        assert_eq!(
            profile_subtitle("work", &profile("Fira Code", 10.5), "work"),
            "Fira Code \u{b7} 10.5 pt"
        );
        assert_eq!(
            profile_subtitle("work", &profile("Fira Code", 12.0), "work"),
            "Fira Code \u{b7} 12 pt"
        );
        assert_eq!(
            profile_subtitle("work", &profile("Fira Code", 10.25), "work"),
            "Fira Code \u{b7} 10.25 pt"
        );
        assert_eq!(
            profile_subtitle("home", &profile("Fira Code", 9.0), "work"),
            "Fira Code \u{b7} 9 pt \u{2014} work",
            "a scheme named otherwise is shown"
        );
        assert_eq!(
            profile_subtitle(
                "work",
                &profile("Evil\u{202e}\u{1b}[31m Mono", 10.0),
                "work"
            ),
            "Evil[31m Mono \u{b7} 10 pt",
            "control and format characters dropped"
        );
    }

    /// A config with profiles `default` (the default), `work` and `home`, in
    /// that order.
    fn three_profiles() -> tililix_core::Config {
        let mut config = tililix_core::Config::default();
        for name in ["default", "work", "home"] {
            config.profiles.remove(name);
            config
                .add_profile(name.to_string(), tililix_core::Profile::default())
                .expect("a fresh profile name");
        }
        config.set_default_profile("default").expect("it exists");
        config
    }

    /// A fresh app on `config` with one presented window. The app saves under
    /// a scratch `XDG_CONFIG_HOME`, returned for the saved file and cleanup.
    fn app_on(
        config: tililix_core::Config,
        tag: &str,
    ) -> (
        crate::application::Application,
        crate::window::Window,
        std::path::PathBuf,
    ) {
        crate::test_display::init_test_display();
        libadwaita::init().expect("adw init");
        let home =
            std::env::temp_dir().join(format!("tililix-prefs-list-{tag}-{}", std::process::id()));
        std::fs::create_dir_all(&home).expect("scratch config home");
        std::env::set_var("XDG_CONFIG_HOME", &home);
        assert!(crate::config_watcher::config_path().starts_with(&home));
        let app = crate::application::Application::default();
        let _ = app.seed_workspace();
        app.set_config_for_test(config);
        let window = crate::window::Window::new_empty(&app);
        window.present();
        (app, window, home)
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

    /// The editor's Back button, once the editor is the visible page.
    fn editor_shown(dialog: &adw::Dialog, title: &str) {
        wait_for("the editor", || {
            descendants(dialog.upcast_ref())
                .into_iter()
                .find_map(|w| w.downcast::<adw::NavigationView>().ok())
                .and_then(|nav| nav.visible_page())
                .is_some_and(|page| page.title().as_str() == title)
        });
        settle();
    }

    /// Opens the preferences on `draft`, showing the profile list.
    fn open(window: &crate::window::Window, draft: &Rc<DraftState>) -> adw::Dialog {
        let dialog = show_preferences_from_draft(window, draft, None);
        wait_for("Preferences to show", || dialog.is_mapped());
        settle();
        dialog
    }

    /// `root` and everything under it, depth-first.
    fn descendants(root: &gtk4::Widget) -> Vec<gtk4::Widget> {
        let mut all = vec![root.clone()];
        let mut child = root.first_child();
        while let Some(c) = child {
            all.extend(descendants(&c));
            child = c.next_sibling();
        }
        all
    }

    /// The group titled `title` under `root`, if shown.
    fn group(root: &impl IsA<gtk4::Widget>, title: &str) -> Option<adw::PreferencesGroup> {
        descendants(root.upcast_ref())
            .into_iter()
            .filter_map(|w| w.downcast::<adw::PreferencesGroup>().ok())
            .find(|g| g.title() == title)
    }

    /// The rows of the group titled `title`, in order.
    fn rows_of(root: &impl IsA<gtk4::Widget>, title: &str) -> Vec<adw::ActionRow> {
        let group = group(root, title).unwrap_or_else(|| panic!("no group {title:?}"));
        descendants(group.upcast_ref())
            .into_iter()
            .filter_map(|w| w.downcast::<adw::ActionRow>().ok())
            .collect()
    }

    /// The titles of the group's rows, in order.
    fn titles(root: &impl IsA<gtk4::Widget>, title: &str) -> Vec<String> {
        rows_of(root, title)
            .iter()
            .map(|row| row.title().to_string())
            .collect()
    }

    /// The row for profile `name` in the group titled `title`.
    fn row(root: &impl IsA<gtk4::Widget>, title: &str, name: &str) -> adw::ActionRow {
        rows_of(root, title)
            .into_iter()
            .find(|row| row.title() == name)
            .unwrap_or_else(|| panic!("no row {name:?} in {title:?}"))
    }

    /// The default star of `row`.
    fn star_of(row: &adw::ActionRow) -> gtk4::Button {
        descendants(row.upcast_ref())
            .into_iter()
            .filter_map(|w| w.downcast::<gtk4::Button>().ok())
            .find(|b| {
                b.icon_name().is_some_and(|icon| {
                    icon == "starred-symbolic" || icon == "non-starred-symbolic"
                })
            })
            .expect("a star")
    }

    /// Whether `row`'s star is filled.
    fn starred(row: &adw::ActionRow) -> bool {
        star_of(row).icon_name().as_deref() == Some("starred-symbolic")
    }

    /// The titles of every preferences group under `root`, in order.
    fn group_titles(root: &impl IsA<gtk4::Widget>) -> Vec<String> {
        descendants(root.upcast_ref())
            .into_iter()
            .filter_map(|w| w.downcast::<adw::PreferencesGroup>().ok())
            .map(|g| g.title().to_string())
            .collect()
    }

    /// The navigation view's visible page under `root`.
    fn visible_page(root: &impl IsA<gtk4::Widget>) -> adw::NavigationPage {
        descendants(root.upcast_ref())
            .into_iter()
            .find_map(|w| w.downcast::<adw::NavigationView>().ok())
            .and_then(|nav| nav.visible_page())
            .expect("a visible page")
    }

    /// The first controller of type `T` on `widget`.
    fn controller<T: IsA<glib::Object>>(widget: &impl IsA<gtk4::Widget>) -> Option<T> {
        let list = widget.observe_controllers();
        (0..list.n_items())
            .filter_map(|i| list.item(i))
            .find_map(|item| item.downcast::<T>().ok())
    }

    /// Presses Alt+`key` on `row` through its key controller; true when consumed.
    fn alt_key(row: &adw::ActionRow, key: gdk4::Key) -> bool {
        use glib::translate::IntoGlib;
        let keys: gtk4::EventControllerKey = controller(row).expect("a key controller");
        keys.emit_by_name::<bool>(
            "key-pressed",
            &[&key.into_glib(), &0u32, &gdk4::ModifierType::ALT_MASK],
        )
    }

    /// Whether the keyboard focus is on `row` or inside it.
    fn holds_focus(row: &adw::ActionRow) -> bool {
        row.root()
            .and_then(|root| root.focus())
            .is_some_and(|focus| {
                &focus == row.upcast_ref::<gtk4::Widget>() || focus.is_ancestor(row)
            })
    }

    /// The saved file's `profile_order`.
    fn saved_order(file: &std::path::Path) -> Vec<String> {
        let saved: toml::Table = std::fs::read_to_string(file)
            .expect("config written")
            .parse()
            .expect("valid TOML");
        saved["profile_order"]
            .as_array()
            .expect("an order")
            .iter()
            .filter_map(|v| v.as_str().map(str::to_string))
            .collect()
    }

    /// The drag handle of `row`, if it has one.
    fn handle_of(row: &adw::ActionRow) -> Option<gtk4::Image> {
        descendants(row.upcast_ref())
            .into_iter()
            .filter_map(|w| w.downcast::<gtk4::Image>().ok())
            .find(|image| {
                image
                    .icon_name()
                    .is_some_and(|n| n == "list-drag-handle-symbolic")
            })
    }

    /// What a drag of `row`'s handle would carry, as its drag source prepares it.
    fn drag_payload(row: &adw::ActionRow) -> glib::Value {
        let handle = handle_of(row).expect("a drag handle");
        let source: gtk4::DragSource = controller(&handle).expect("a drag source");
        let provider = source
            .emit_by_name::<Option<gdk4::ContentProvider>>("prepare", &[&0.0f64, &0.0f64])
            .expect("a payload");
        provider
            .value(ProfileDrag::static_type())
            .expect("the payload is a profile drag")
    }

    /// Drops `payload` onto `target`, as a drag ends there.
    fn drop_onto(target: &adw::ActionRow, payload: glib::Value) -> bool {
        let drop: gtk4::DropTarget = controller(target).expect("a drop target");
        // The signal carries a GValue holding the payload.
        let carried = glib::value::BoxedValue(payload);
        drop.emit_by_name::<bool>("drop", &[&carried, &0.0f64, &0.0f64])
    }

    /// Starring a profile renamed in the draft (not applied yet) makes its
    /// saved name the live default and keeps the draft name in the draft.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh profile_list_star_on_a_renamed_profile"]
    fn profile_list_star_on_a_renamed_profile_sets_the_live_default() {
        let (app, window, home) = app_on(three_profiles(), "star");
        let draft = DraftState::new(app.config());
        draft
            .config
            .borrow_mut()
            .rename_profile_config("work", "night")
            .expect("free name");
        draft
            .renames
            .borrow_mut()
            .push(("work".to_string(), "night".to_string()));
        draft.mark_dirty();
        let dialog = open(&window, &draft);

        star_of(&row(&dialog, "Profiles", "night")).emit_clicked();

        assert_eq!(app.config().default_profile, "work", "under its saved name");
        assert_eq!(draft.config.borrow().default_profile, "night");
        assert!(starred(&row(&dialog, "Profiles", "night")));
        assert!(!starred(&row(&dialog, "Profiles", "default")));
        assert!(draft.dirty.get(), "the rename is still pending");

        dialog.force_close();
        let _ = std::fs::remove_dir_all(&home);
    }

    /// Renaming a profile in its editor, then Back and Apply, brings the list
    /// back under the new name: the row and the Current row show it, its star
    /// sets the live default, drags onto and from it reorder, and the focus
    /// is back on its row.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh profile_list_shows_a_rename_applied_on_back"]
    fn profile_list_shows_a_rename_applied_on_back() {
        let (app, window, home) = app_on(three_profiles(), "back-apply");
        let draft = DraftState::new(app.config());
        *draft.current_profile.borrow_mut() = Some("work".to_string());
        let dialog = open(&window, &draft);

        row(&dialog, "Profiles", "work").emit_by_name::<()>("activated", &[]);
        editor_shown(&dialog, "work");
        let editor = visible_page(&dialog);
        descendants(editor.upcast_ref())
            .into_iter()
            .filter_map(|w| w.downcast::<adw::EntryRow>().ok())
            .find(|r| r.title() == "Name")
            .expect("the Name row")
            .set_text("night");
        settle();
        descendants(editor.upcast_ref())
            .into_iter()
            .filter_map(|w| w.downcast::<gtk4::Button>().ok())
            .find(|b| b.tooltip_text().as_deref() == Some("Back"))
            .expect("the editor's back button")
            .emit_clicked();
        let find_question = || {
            descendants(window.upcast_ref())
                .into_iter()
                .find_map(|w| w.downcast::<adw::AlertDialog>().ok())
        };
        wait_for("the question", || find_question().is_some());
        let question = find_question().expect("the question");
        question.emit_by_name::<()>("response", &[&"apply"]);
        question.force_close();
        wait_for("the list again", || {
            visible_page(&dialog).title().as_str() == "Preferences"
                && titles(&dialog, "Profiles") == ["default", "night", "home"]
        });
        settle();

        assert_eq!(visible_page(&dialog).title().as_str(), "Preferences");
        assert_eq!(titles(&dialog, "Profiles"), ["default", "night", "home"]);
        assert_eq!(titles(&dialog, "Current"), ["night"]);
        assert!(
            holds_focus(&row(&dialog, "Profiles", "night")),
            "the focus is back on the edited row"
        );

        star_of(&row(&dialog, "Profiles", "night")).emit_clicked();
        assert_eq!(app.config().default_profile, "night");
        assert!(starred(&row(&dialog, "Current", "night")));

        let payload = drag_payload(&row(&dialog, "Profiles", "home"));
        assert!(drop_onto(&row(&dialog, "Profiles", "night"), payload));
        assert_eq!(
            app.config().ordered_profile_names(),
            ["default", "home", "night"]
        );
        let payload = drag_payload(&row(&dialog, "Profiles", "night"));
        assert!(drop_onto(&row(&dialog, "Profiles", "default"), payload));
        assert_eq!(
            app.config().ordered_profile_names(),
            ["night", "default", "home"]
        );

        dialog.force_close();
        let _ = std::fs::remove_dir_all(&home);
    }

    /// A profile only the draft has cannot be made the default, in the list
    /// or the Current row, until Apply; back on the list after Apply it can.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh profile_list_star_waits_for_apply"]
    fn profile_list_star_waits_for_apply_on_a_draft_only_profile() {
        let (app, window, home) = app_on(three_profiles(), "draft-star");
        let draft = DraftState::new(app.config());
        draft
            .config
            .borrow_mut()
            .add_profile("Profile".to_string(), tililix_core::Profile::default())
            .expect("a fresh name");
        draft.mark_dirty();
        *draft.current_profile.borrow_mut() = Some("Profile".to_string());
        let dialog = open(&window, &draft);

        for group in ["Profiles", "Current"] {
            let star = star_of(&row(&dialog, group, "Profile"));
            assert!(!star.is_sensitive(), "{group}");
            assert_eq!(
                star.tooltip_text().as_deref(),
                Some("Apply first to make this the default"),
                "{group}"
            );
        }
        assert!(star_of(&row(&dialog, "Profiles", "work")).is_sensitive());

        row(&dialog, "Profiles", "Profile").emit_by_name::<()>("activated", &[]);
        editor_shown(&dialog, "Profile");
        draft.commit(&app);
        descendants(visible_page(&dialog).upcast_ref())
            .into_iter()
            .filter_map(|w| w.downcast::<gtk4::Button>().ok())
            .find(|b| b.tooltip_text().as_deref() == Some("Back"))
            .expect("the editor's back button")
            .emit_clicked();
        wait_for("the list again", || {
            visible_page(&dialog).title().as_str() == "Preferences"
        });
        settle();

        for group in ["Profiles", "Current"] {
            assert!(
                star_of(&row(&dialog, group, "Profile")).is_sensitive(),
                "{group}"
            );
        }
        star_of(&row(&dialog, "Profiles", "Profile")).emit_clicked();
        assert_eq!(app.config().default_profile, "Profile");

        dialog.force_close();
        let _ = std::fs::remove_dir_all(&home);
    }

    /// Deleting a profile only the draft has turns Apply off when nothing
    /// else is pending, and leaves it on when something is.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh profile_list_deleting_a_draft_only_profile"]
    fn profile_list_deleting_a_draft_only_profile_rechecks_apply() {
        let (app, _window, home) = app_on(three_profiles(), "draft-delete");
        let draft = DraftState::new(app.config());
        let apply = gtk4::Button::with_label("Apply");
        draft.register_apply_button(&apply);
        let add = |name: &str| {
            draft
                .config
                .borrow_mut()
                .add_profile(name.to_string(), tililix_core::Profile::default())
                .expect("a fresh name");
            draft.mark_dirty();
        };

        add("Profile");
        assert!(apply.is_sensitive());
        super::super::delete_profile_now(&app, &draft, "Profile").expect("deleted");
        assert!(!draft.dirty.get(), "nothing left to apply");
        assert!(!apply.is_sensitive());

        add("Profile");
        add("Other");
        super::super::delete_profile_now(&app, &draft, "Profile").expect("deleted");
        assert!(draft.dirty.get(), "Other is still pending");
        assert!(apply.is_sensitive());

        let _ = std::fs::remove_dir_all(&home);
    }

    /// The draft's current profile shows alone in a "Current" group above the
    /// list (which keeps it in place); its star and the list's move together;
    /// activating it opens its editor; it follows a rename across a reopen and
    /// back on discard; no group without a current profile, once deleted, or
    /// when it is the only profile.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh profile_list_current_group"]
    fn profile_list_current_group() {
        let (app, window, home) = app_on(three_profiles(), "current");
        let draft = DraftState::new(app.config());
        let dialog = open(&window, &draft);
        assert!(group(&dialog, "Current").is_none(), "no current profile");
        dialog.force_close();
        wait_for("the dialog to go", || dialog.parent().is_none());

        *draft.current_profile.borrow_mut() = Some("work".to_string());
        let dialog = open(&window, &draft);
        let groups = group_titles(&dialog);
        let at = |title: &str| groups.iter().position(|g| g == title);
        assert!(
            at("Current").is_some() && at("Current") < at("Profiles"),
            "{groups:?}"
        );
        assert_eq!(titles(&dialog, "Current"), ["work"]);
        assert_eq!(titles(&dialog, "Profiles"), ["default", "work", "home"]);

        star_of(&row(&dialog, "Current", "work")).emit_clicked();
        assert_eq!(app.config().default_profile, "work");
        assert!(
            starred(&row(&dialog, "Profiles", "work")),
            "the list follows"
        );
        assert!(!starred(&row(&dialog, "Profiles", "default")));
        star_of(&row(&dialog, "Profiles", "default")).emit_clicked();
        assert!(
            !starred(&row(&dialog, "Current", "work")),
            "Current follows"
        );
        assert_eq!(app.config().default_profile, "default");

        row(&dialog, "Current", "work").emit_by_name::<()>("activated", &[]);
        editor_shown(&dialog, "work");
        let editor = visible_page(&dialog);
        assert_eq!(editor.title().as_str(), "work", "its editor");

        // A rename in the editor, then a reopen (deleting another profile).
        let name_row = descendants(editor.upcast_ref())
            .into_iter()
            .filter_map(|w| w.downcast::<adw::EntryRow>().ok())
            .find(|r| r.title() == "Name")
            .expect("the Name row");
        name_row.set_text("night");
        settle();
        super::super::confirm_profile_deletion(&app, &draft, &dialog, "home".to_string())
            .emit_by_name::<()>("response", &[&"delete"]);
        wait_for("Preferences to reopen", || {
            window
                .visible_dialog()
                .is_some_and(|d| d != dialog && d.is_mapped())
        });
        settle();
        let reopened = window.visible_dialog().expect("the preferences reopened");
        assert_eq!(
            titles(&reopened, "Current"),
            ["night"],
            "follows the rename"
        );

        // Discard: back to the saved name.
        draft.discard(&app);
        reopened.force_close();
        wait_for("the dialog to go", || reopened.parent().is_none());
        let dialog = open(&window, &draft);
        assert_eq!(titles(&dialog, "Current"), ["work"]);

        // Deleting the current profile leaves the group out.
        super::super::confirm_profile_deletion(&app, &draft, &dialog, "work".to_string())
            .emit_by_name::<()>("response", &[&"delete"]);
        wait_for("Preferences to reopen", || {
            window
                .visible_dialog()
                .is_some_and(|d| d != dialog && d.is_mapped())
        });
        settle();
        let reopened = window.visible_dialog().expect("the preferences reopened");
        assert!(group(&reopened, "Current").is_none());

        // A lone profile is not shown twice: the list alone holds it, until
        // a second profile comes.
        *draft.current_profile.borrow_mut() = Some("default".to_string());
        reopened.force_close();
        wait_for("the dialog to go", || reopened.parent().is_none());
        let dialog = open(&window, &draft);
        assert!(group(&dialog, "Current").is_none(), "the only profile");
        assert_eq!(titles(&dialog, "Profiles"), ["default"]);
        dialog.force_close();
        wait_for("the dialog to go", || dialog.parent().is_none());
        draft
            .config
            .borrow_mut()
            .add_profile("extra".to_string(), tililix_core::Profile::default())
            .expect("a fresh name");
        draft.mark_dirty();
        let reopened = open(&window, &draft);
        assert_eq!(titles(&reopened, "Current"), ["default"], "two profiles");

        reopened.force_close();
        let _ = std::fs::remove_dir_all(&home);
    }

    /// Alt+Up/Down move a row by one (not past the ends, where the key is
    /// left to others), the focus following it; the live config and the file
    /// take the order at once; Apply stays off and Discard keeps it.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh profile_list_keys_reorder"]
    fn profile_list_keys_reorder_the_rows_and_the_live_order() {
        let (app, window, home) = app_on(three_profiles(), "keys");
        let config_file = crate::config_watcher::config_path();
        let draft = DraftState::new(app.config());
        let apply = gtk4::Button::with_label("Apply");
        draft.register_apply_button(&apply);
        let dialog = open(&window, &draft);
        let live_order = || app.config().ordered_profile_names();

        let home_row = row(&dialog, "Profiles", "home");
        assert!(
            home_row.grab_focus(),
            "precondition: the row takes the focus"
        );
        assert!(alt_key(&home_row, gdk4::Key::Up));
        assert_eq!(titles(&dialog, "Profiles"), ["default", "home", "work"]);
        assert_eq!(live_order(), ["default", "home", "work"]);
        assert!(
            holds_focus(&row(&dialog, "Profiles", "home")),
            "the focus follows the moved row"
        );

        assert!(
            !alt_key(&row(&dialog, "Profiles", "default"), gdk4::Key::Up),
            "the first row cannot go up"
        );
        assert!(
            !alt_key(&row(&dialog, "Profiles", "work"), gdk4::Key::Down),
            "the last row cannot go down"
        );
        assert!(alt_key(
            &row(&dialog, "Profiles", "default"),
            gdk4::Key::Down
        ));
        assert_eq!(live_order(), ["home", "default", "work"]);
        assert_eq!(
            rows_of(&dialog, "Profiles").len(),
            3,
            "rebuilt in place, nothing doubled"
        );
        let add_last = descendants(group(&dialog, "Profiles").expect("the list").upcast_ref())
            .into_iter()
            .rev()
            .find_map(|w| w.downcast::<gtk4::Button>().ok())
            .and_then(|b| b.label());
        assert_eq!(
            add_last.as_deref(),
            Some("Add Profile"),
            "Add Profile stays last"
        );

        assert!(!draft.dirty.get(), "a move is not an edit to Apply");
        assert!(!apply.is_sensitive());
        // The write is debounced by 500 ms.
        wait_for("the order on disk", || {
            std::fs::read_to_string(&config_file)
                .ok()
                .and_then(|text| text.parse::<toml::Table>().ok())
                .is_some_and(|saved| {
                    saved
                        .get("profile_order")
                        .and_then(|o| o.as_array())
                        .is_some_and(|o| {
                            o.iter()
                                .filter_map(|v| v.as_str())
                                .eq(["home", "default", "work"])
                        })
                })
        });
        assert_eq!(saved_order(&config_file), ["home", "default", "work"]);

        draft.discard(&app);
        assert_eq!(
            draft.config.borrow().ordered_profile_names(),
            ["home", "default", "work"],
            "Discard keeps the order"
        );

        dialog.force_close();
        let _ = std::fs::remove_dir_all(&home);
    }

    /// A move while a rename is pending reaches the live config under the
    /// saved name; Apply then carries the order under the new name.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh profile_list_move_during_a_pending_rename"]
    fn profile_list_move_during_a_pending_rename() {
        let (app, window, home) = app_on(three_profiles(), "rename-move");
        let draft = DraftState::new(app.config());
        draft
            .config
            .borrow_mut()
            .rename_profile_config("work", "night")
            .expect("free name");
        draft
            .renames
            .borrow_mut()
            .push(("work".to_string(), "night".to_string()));
        draft.mark_dirty();
        let dialog = open(&window, &draft);

        assert!(alt_key(&row(&dialog, "Profiles", "night"), gdk4::Key::Down));
        assert_eq!(
            app.config().ordered_profile_names(),
            ["default", "home", "work"]
        );
        assert!(draft.dirty.get(), "the rename is still pending");

        draft.commit(&app);
        assert_eq!(
            app.config().ordered_profile_names(),
            ["default", "home", "night"]
        );

        dialog.force_close();
        let _ = std::fs::remove_dir_all(&home);
    }

    /// List rows carry a leading handle (before the star) holding the drag source,
    /// and take drops; the Current row and Add Profile do neither. A drop
    /// moves the dragged profile to the target's place, live; a stale index
    /// is resolved by name; a payload from another list, or anything else,
    /// is refused.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh profile_list_drag_reorders"]
    fn profile_list_drag_reorders_the_rows_and_the_live_order() {
        let (app, window, home) = app_on(three_profiles(), "drag");
        let draft = DraftState::new(app.config());
        *draft.current_profile.borrow_mut() = Some("work".to_string());
        let dialog = open(&window, &draft);
        let live_order = || app.config().ordered_profile_names();

        for list_row in rows_of(&dialog, "Profiles") {
            let parts = descendants(list_row.upcast_ref());
            let at_icon = |icon: &str| {
                parts.iter().position(|w| {
                    w.downcast_ref::<gtk4::Image>()
                        .and_then(gtk4::Image::icon_name)
                        .is_some_and(|n| n == icon)
                })
            };
            let handle = at_icon("list-drag-handle-symbolic");
            let star = parts.iter().position(|w| w.is::<gtk4::Button>());
            assert!(
                handle.is_some() && handle < star,
                "handle leads the row, before the star"
            );
            assert!(
                controller::<gtk4::DragSource>(&list_row).is_none(),
                "drag on the handle only"
            );
            assert!(controller::<gtk4::DropTarget>(&list_row).is_some());
        }
        let current = row(&dialog, "Current", "work");
        assert!(handle_of(&current).is_none());
        assert!(controller::<gtk4::DropTarget>(&current).is_none());
        assert!(controller::<gtk4::EventControllerKey>(&current).is_none());
        let add = descendants(dialog.upcast_ref())
            .into_iter()
            .filter_map(|w| w.downcast::<gtk4::Button>().ok())
            .find(|b| b.label().as_deref() == Some("Add Profile"))
            .expect("Add Profile");
        assert!(controller::<gtk4::DropTarget>(&add).is_none());

        // home (index 2) dropped onto default (index 0).
        let payload = drag_payload(&row(&dialog, "Profiles", "home"));
        assert!(drop_onto(&row(&dialog, "Profiles", "default"), payload));
        assert_eq!(titles(&dialog, "Profiles"), ["home", "default", "work"]);
        assert_eq!(live_order(), ["home", "default", "work"]);
        assert_eq!(titles(&dialog, "Current"), ["work"], "Current is not moved");

        // A stale index: found again by name.
        let mut stale: ProfileDrag = drag_payload(&row(&dialog, "Profiles", "work"))
            .get()
            .expect("a profile drag");
        stale.from = 0;
        assert!(drop_onto(
            &row(&dialog, "Profiles", "home"),
            stale.to_value()
        ));
        assert_eq!(live_order(), ["work", "home", "default"]);

        // Refused: another list's payload, a bare number.
        let foreign = ProfileDrag {
            list: u64::MAX,
            from: 0,
            name: "work".to_string(),
        };
        assert!(!drop_onto(
            &row(&dialog, "Profiles", "default"),
            foreign.to_value()
        ));
        assert!(!drop_onto(
            &row(&dialog, "Profiles", "default"),
            2u32.to_value()
        ));
        assert_eq!(live_order(), ["work", "home", "default"], "nothing moved");

        dialog.force_close();
        let _ = std::fs::remove_dir_all(&home);
    }
}
