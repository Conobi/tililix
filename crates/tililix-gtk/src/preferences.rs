//! Preferences dialog with deferred-apply.
//!
//! Composes the same widget tree as `AdwPreferencesDialog` — an `AdwDialog`
//! with NavigationView, BreakpointBin, ViewStack, and ViewSwitcher — plus
//! an Apply button in the header bar. Field edits stay local to a draft
//! `Config` until Apply; closing without Apply discards.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gtk4::prelude::*;
use libadwaita as adw;
use tililix_i18n::{gettext, gettext_f, ngettext_f, pgettext, pgettext_f, Lang};

/// Removes the built-in scroll controller from a Scale so scroll events
/// propagate to the parent ScrolledWindow instead of adjusting the slider.
fn strip_scroll_controller(widget: &gtk4::Scale) {
    let list = widget.observe_controllers();
    for i in 0..list.n_items() {
        if let Some(ctrl) = list
            .item(i)
            .and_then(|o| o.downcast::<gtk4::EventControllerScroll>().ok())
        {
            widget.remove_controller(&ctrl);
            break;
        }
    }
}
use libadwaita::prelude::*;

mod font_features;
pub(crate) mod font_picker;
pub(crate) mod percent_scale;
mod profile_list;
pub(crate) mod shaders;
use font_features::{FeatureLister, ShownFeatures};
use percent_scale::{connect_user_change, whole_percent_scale, FrameCoalescer};

/// Shared mutable state for the deferred-apply dialog.
///
/// All field handlers mutate `config` freely. `commit()` replays workspace
/// renames and pushes the draft to the live app in one shot.
struct DraftState {
    config: RefCell<tililix_core::Config>,
    dirty: Cell<bool>,
    /// A field shows a refused value: Apply is off, since the draft still
    /// holds the last accepted one (e.g. "Wor" while "Work" is taken).
    refused: Cell<bool>,
    renames: RefCell<Vec<(String, String)>>,
    /// The profile the opening window's focused pane runs on, under its
    /// draft name (it follows renames); `None` leaves out the Current group.
    current_profile: RefCell<Option<String>>,
    apply_buttons: RefCell<Vec<gtk4::Button>>,
    /// The sound theme's listing, shared by every sound row of this dialog.
    themes: std::cell::OnceCell<Rc<crate::sound_picker::ThemeList>>,
    /// The Accent Colour chips, repainted when Apply changes the scheme they read.
    accent: RefCell<Option<AccentChips>>,
}

impl DraftState {
    fn new(config: tililix_core::Config) -> Rc<Self> {
        Rc::new(Self {
            config: RefCell::new(config),
            dirty: Cell::new(false),
            refused: Cell::new(false),
            renames: RefCell::new(Vec::new()),
            current_profile: RefCell::new(None),
            apply_buttons: RefCell::new(Vec::new()),
            themes: std::cell::OnceCell::new(),
            accent: RefCell::new(None),
        })
    }

    /// The sound theme's listing, made by the first sound row that asks.
    fn themes(&self) -> Rc<crate::sound_picker::ThemeList> {
        Rc::clone(
            self.themes
                .get_or_init(crate::sound_picker::ThemeList::live),
        )
    }

    /// Keeps the current profile pointing at its profile through a rename.
    fn follow_rename(&self, old: &str, new: &str) {
        let mut current = self.current_profile.borrow_mut();
        if current.as_deref() == Some(old) {
            *current = Some(new.to_string());
        }
    }

    /// Gives the current profile its saved name back; called before a
    /// discard drops the pending renames. A name the core mapping refuses
    /// (a profile only the draft has) leaves out the Current group.
    fn revert_current_profile(&self) {
        let saved =
            self.current_profile.borrow().as_deref().and_then(|name| {
                tililix_core::config::live_profile_name(&self.renames.borrow(), name)
            });
        *self.current_profile.borrow_mut() = saved;
    }

    fn mark_dirty(&self) {
        self.dirty.set(true);
        self.refresh_apply_buttons();
    }

    /// Clears the dirty mark (and turns Apply off) once the draft matches
    /// `live` with no rename pending: an edit undone by another, such as
    /// deleting a profile only the draft had.
    fn recheck_dirty(&self, live: &tililix_core::Config) {
        if self.renames.borrow().is_empty() && *self.config.borrow() == *live {
            self.dirty.set(false);
            self.refresh_apply_buttons();
        }
    }

    /// Marks whether a field shows a refused value, which holds Apply off.
    fn set_refused(&self, refused: bool) {
        self.refused.set(refused);
        self.refresh_apply_buttons();
    }

    /// Whether Apply would commit: edits pending and none refused.
    fn can_apply(&self) -> bool {
        self.dirty.get() && !self.refused.get()
    }

    fn refresh_apply_buttons(&self) {
        let on = self.can_apply();
        for btn in self.apply_buttons() {
            btn.set_sensitive(on);
        }
    }

    /// A snapshot of the Apply buttons, so no borrow is held while GTK
    /// runs: a sensitivity or focus change can emit signals whose handlers
    /// register a button and would panic on a live borrow.
    fn apply_buttons(&self) -> Vec<gtk4::Button> {
        self.apply_buttons.borrow().clone()
    }

    fn register_apply_button(&self, btn: &gtk4::Button) {
        btn.set_sensitive(self.can_apply());
        self.apply_buttons.borrow_mut().push(btn.clone());
    }

    /// Drops every unapplied edit: the draft becomes the live config again.
    fn discard(&self, app: &crate::application::Application) {
        *self.config.borrow_mut() = app.config();
        self.revert_current_profile();
        self.renames.borrow_mut().clear();
        self.dirty.set(false);
        self.refused.set(false);
        self.refresh_apply_buttons();
    }

    /// Replays workspace renames, commits the draft, resets dirty state, and repaints the
    /// accent chips for the scheme the commit may have changed.
    ///
    /// Disabling a focused Apply button leaves its window with no focus at
    /// all, and key events then stop at the window: Escape never reaches the
    /// navigation view, so it no longer goes back to the profile list. The
    /// focus is therefore handed to the first focusable widget of the page
    /// the button sits on.
    fn commit(&self, app: &crate::application::Application) {
        // Ctrl+S emits `clicked` even on an insensitive button.
        if self.refused.get() {
            return;
        }
        let config = self.config.borrow().clone();
        for (old, new) in self.renames.borrow().iter() {
            let _ = app.workspace().borrow_mut().rename_profile(old, new);
        }
        app.apply_and_persist_config(config);
        if let Some(accent) = self.accent.borrow().as_ref() {
            accent.redraw();
        }
        self.dirty.set(false);
        self.renames.borrow_mut().clear();
        for btn in self.apply_buttons() {
            let had_focus = btn.has_focus();
            btn.set_sensitive(false);
            if had_focus {
                if let Some(page) = btn.ancestor(adw::NavigationPage::static_type()) {
                    page.child_focus(gtk4::DirectionType::TabForward);
                }
            }
        }
    }
}

/// Presents the preferences dialog on the given window, with the profile its
/// focused pane runs on as the "Current" profile.
pub(crate) fn show_preferences(window: &crate::window::Window) {
    let app: crate::application::Application = window
        .application()
        .and_downcast::<crate::application::Application>()
        .expect("window always belongs to an Application");
    let config = app.config();
    let pane_profile = window
        .selected_tab()
        .and_then(|tab| tab.focused_pane_profile());
    let current = current_profile_name(pane_profile.as_deref(), &config);
    let draft = DraftState::new(config);
    *draft.current_profile.borrow_mut() = current;
    show_preferences_from_draft(window, &draft, None);
}

/// The profile a pane with override `pane_profile` runs on, picked as
/// [`tililix_core::resolve_profile`] does: the override if the config has
/// it, else the default if the config has it; `None` on the built-in
/// fallback.
fn current_profile_name(
    pane_profile: Option<&str>,
    config: &tililix_core::Config,
) -> Option<String> {
    [pane_profile, Some(config.default_profile.as_str())]
        .into_iter()
        .flatten()
        .find(|name| config.profiles.contains_key(*name))
        .map(str::to_string)
}

/// The theme list's rows: the display name as plain text, then the theme's swatch
/// ([`crate::theme_swatch`]). `choices` (from [`scheme_choices`]) gives each position its
/// theme; `themes` resolves it. Preferences' theme combo and the first-run setup's More
/// themes page both list themes with it.
pub(crate) fn theme_list_factory(
    choices: Rc<Vec<(String, String)>>,
    themes: Rc<tililix_core::ThemeLibrary>,
) -> gtk4::SignalListItemFactory {
    let factory = gtk4::SignalListItemFactory::new();
    factory.connect_setup(|_, item| {
        let item = item.downcast_ref::<gtk4::ListItem>().expect("ListItem");
        let hbox = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
        hbox.set_margin_start(6);
        hbox.set_margin_end(6);
        hbox.set_margin_top(4);
        hbox.set_margin_bottom(4);
        let label = gtk4::Label::new(None);
        label.set_halign(gtk4::Align::Start);
        label.set_hexpand(true);
        hbox.append(&label);
        let swatch = gtk4::DrawingArea::builder()
            .content_width(crate::theme_swatch::SWATCH_SIZE.0)
            .content_height(crate::theme_swatch::SWATCH_SIZE.1)
            .valign(gtk4::Align::Center)
            .build();
        hbox.append(&swatch);
        item.set_child(Some(&hbox));
    });
    factory.connect_bind(move |_, item| {
        let item = item.downcast_ref::<gtk4::ListItem>().expect("ListItem");
        let Some((slug, shown)) = choices.get(item.position() as usize) else {
            return;
        };
        let Some(hbox) = item.child().and_downcast::<gtk4::Box>() else {
            return;
        };
        if let Some(label) = hbox.first_child().and_downcast::<gtk4::Label>() {
            // `set_text` also turns `use-markup` off: the title is never markup.
            label.set_text(shown);
        }
        if let Some(swatch) = hbox.last_child().and_downcast::<gtk4::DrawingArea>() {
            let (scheme, _) = tililix_core::color_scheme::resolve_color_scheme(slug, &themes);
            crate::theme_swatch::show_on(&swatch, scheme);
        }
    });
    factory
}

/// The theme combo's entries in display order (locale collation of the display name, then
/// slug; `tililix` added when the folder lacks it): `(slug, label)`, the label being the
/// display name, always shown as plain text.
pub(crate) fn scheme_choices(themes: &tililix_core::ThemeLibrary) -> Vec<(String, String)> {
    themes
        .listed(|name| glib::CollationKey::from(name))
        .into_iter()
        .map(|scheme| (scheme.name.clone(), scheme.display_name.clone()))
        .collect()
}

/// Builds and presents a preferences dialog from an existing draft.
///
/// Replicates the `AdwPreferencesDialog` widget tree with an Apply button
/// in the header bar. `navigate_to_profile` auto-pushes a profile editor
/// subpage after open (used after add/clone). Returns the presented dialog.
fn show_preferences_from_draft(
    window: &crate::window::Window,
    draft: &Rc<DraftState>,
    navigate_to_profile: Option<&str>,
) -> adw::Dialog {
    let app: crate::application::Application = window
        .application()
        .and_downcast::<crate::application::Application>()
        .expect("window always belongs to an Application");

    let dialog = adw::Dialog::new();
    // Translators: [window-title] Preferences window. Title of the settings window. Max 30 chars.
    dialog.set_title(&pgettext("preferences", "Preferences"));
    dialog.set_content_width(640);
    dialog.set_content_height(700);
    dialog.add_css_class("preferences");

    let toast_overlay = adw::ToastOverlay::new();
    let nav = adw::NavigationView::new();

    // ── Pages ──────────────────────────────────────────────────────
    let pages_stack = adw::ViewStack::new();

    let profiles_page = build_profiles_page(&app, draft, &nav, &dialog);
    let vsp = pages_stack.add_titled(
        &profiles_page,
        Some("profiles"),
        // Translators: [label] Preferences › Page switcher. The page listing the profiles. Max 20 chars.
        &pgettext("preferences-page", "Profiles"),
    );
    vsp.set_icon_name(Some("system-users-symbolic"));

    let toast_for_rows: Rc<dyn Fn(adw::Toast)> = {
        let overlay = toast_overlay.downgrade();
        Rc::new(move |toast| {
            if let Some(overlay) = overlay.upgrade() {
                overlay.add_toast(toast);
            }
        })
    };
    let general_page = build_general_page(&app, draft, toast_for_rows);
    let vsp = pages_stack.add_titled(
        &general_page,
        Some("general"),
        // Translators: [label] Preferences › Page switcher. The page with settings shared by every profile. Max 20 chars.
        &pgettext("preferences-page", "General"),
    );
    vsp.set_icon_name(Some("preferences-system-symbolic"));

    // ── Header bar ─────────────────────────────────────────────────
    let header = adw::HeaderBar::new();
    header.set_centering_policy(adw::CenteringPolicy::Strict);

    // Title: stack switches between ViewSwitcher (wide) and WindowTitle (narrow).
    let title_stack = gtk4::Stack::new();
    title_stack.set_transition_type(gtk4::StackTransitionType::Crossfade);

    let switcher = adw::ViewSwitcher::new();
    switcher.set_stack(Some(&pages_stack));
    switcher.set_policy(adw::ViewSwitcherPolicy::Wide);
    title_stack.add_named(&switcher, Some("wide"));

    // Translators: [window-title] Preferences window. Title of the settings window. Max 30 chars.
    let title_label = adw::WindowTitle::new(&pgettext("preferences", "Preferences"), "");
    title_stack.add_named(&title_label, Some("narrow"));
    title_stack.set_visible_child_name("wide");

    header.set_title_widget(Some(&title_stack));

    // ── Inner toolbar (pages + bottom switcher bar) ────────────────
    let inner_toolbar = adw::ToolbarView::new();
    inner_toolbar.set_content(Some(&pages_stack));

    let bottom_bar = adw::ViewSwitcherBar::new();
    bottom_bar.set_stack(Some(&pages_stack));
    bottom_bar.set_reveal(false);
    inner_toolbar.add_bottom_bar(&bottom_bar);

    // ── Outer toolbar (header + inner) ─────────────────────────────
    let outer_toolbar = adw::ToolbarView::new();
    outer_toolbar.add_top_bar(&header);
    outer_toolbar.add_top_bar(&save_error_banner(&app));
    outer_toolbar.set_content(Some(&inner_toolbar));

    // ── Responsive breakpoint (≤600sp → bottom bar mode) ──────────
    let breakpoint_bin = adw::BreakpointBin::new();
    breakpoint_bin.set_child(Some(&outer_toolbar));

    let condition = adw::BreakpointCondition::new_length(
        adw::BreakpointConditionLengthType::MaxWidth,
        600.0,
        adw::LengthUnit::Sp,
    );
    let breakpoint = adw::Breakpoint::new(condition);
    breakpoint.add_setter(
        &title_stack,
        "visible-child-name",
        Some(&"narrow".to_value()),
    );
    breakpoint.add_setter(&bottom_bar, "reveal", Some(&true.to_value()));
    breakpoint_bin.add_breakpoint(breakpoint);

    // ── Navigation ─────────────────────────────────────────────────
    // Translators: [window-title] Preferences window. Title of the settings window. Max 30 chars.
    let main_title = pgettext("preferences", "Preferences");
    let main_page = adw::NavigationPage::new(&breakpoint_bin, &main_title);
    nav.push(&main_page);

    if let Some(profile_name) = navigate_to_profile {
        let config = draft.config.borrow().clone();
        let subpage = build_profile_editor(profile_name, &config, &app, draft, &nav, &dialog);
        nav.push(&subpage);
    }

    toast_overlay.set_child(Some(&nav));
    dialog.set_child(Some(&toast_overlay));
    guard_unapplied_changes(&dialog, &app, draft);

    dialog.present(Some(window));
    dialog
}

/// Makes closing `dialog` with unapplied edits ask first, through
/// [`ask_about_unapplied`]. Code that reopens the dialog on the same draft
/// uses `force_close`, which skips the question.
fn guard_unapplied_changes(
    dialog: &adw::Dialog,
    app: &crate::application::Application,
    draft: &Rc<DraftState>,
) {
    dialog.set_can_close(false);
    let app = app.clone();
    let draft = Rc::clone(draft);
    dialog.connect_close_attempt(move |dialog| {
        let dialog_weak = dialog.downgrade();
        ask_about_unapplied(dialog.upcast_ref(), &app, &draft, move |_| {
            if let Some(dialog) = dialog_weak.upgrade() {
                dialog.force_close();
            }
        });
    });
}

/// Runs `leave` at once without unapplied edits; otherwise asks first:
/// Cancel stays, Discard reverts the draft to the live config then leaves,
/// Apply commits then leaves (off while a field shows a refused value).
/// `leave` gets whether the draft was discarded.
fn ask_about_unapplied(
    parent: &gtk4::Widget,
    app: &crate::application::Application,
    draft: &Rc<DraftState>,
    leave: impl Fn(bool) + 'static,
) {
    if !draft.dirty.get() {
        leave(false);
        return;
    }
    let alert = adw::AlertDialog::new(
        // Translators: [dialog-heading] Preferences › Apply Changes dialog. Asks whether to apply the edits before leaving. Max 40 chars.
        Some(&gettext("Apply Changes?")),
        Some(&gettext(
            // Translators: [dialog-body] Preferences › Apply Changes dialog. Shown when closing with unapplied edits.
            "Your changes are not applied yet. Discarded changes are lost.",
        )),
    );
    // Translators: [dialog-response] Preferences › Apply Changes and Delete Profile dialogs. Closes the dialog and does nothing. Max 20 chars.
    alert.add_response("cancel", &gettext("Cancel"));
    // Translators: [dialog-response] Preferences › Apply Changes dialog. Throws the edits away. Max 20 chars.
    alert.add_response("discard", &gettext("Discard"));
    // Translators: [dialog-response] Preferences › Apply Changes dialog. Saves the edits, then leaves. Max 20 chars.
    alert.add_response("apply", &gettext("Apply"));
    alert.set_response_appearance("discard", adw::ResponseAppearance::Destructive);
    alert.set_response_appearance("apply", adw::ResponseAppearance::Suggested);
    let can_apply = draft.can_apply();
    alert.set_response_enabled("apply", can_apply);
    alert.set_default_response(Some(if can_apply { "apply" } else { "cancel" }));
    alert.set_close_response("cancel");
    let app = app.clone();
    let draft = Rc::clone(draft);
    alert.connect_response(None, move |_, response| match response {
        "apply" => {
            draft.commit(&app);
            leave(false);
        }
        "discard" => {
            draft.discard(&app);
            leave(true);
        }
        _ => {}
    });
    alert.present(Some(parent));
}

/// A banner under a page's header bar that shows while saving the config
/// fails. A banner rather than a toast: the failure is a state that lasts
/// until a save succeeds, which is what the GNOME HIG gives banners.
fn save_error_banner(app: &crate::application::Application) -> adw::Banner {
    let banner = adw::Banner::new("");
    banner.set_use_markup(false);
    app.track_save_banner(&banner);
    banner
}

/// Makes Return in `row` press `apply` while edits are pending.
///
/// The editor's Return shortcut sits on the page and never sees a Return
/// typed in an entry: the entry's own activate binding consumes it first.
fn apply_on_entry_activated(row: &adw::EntryRow, apply: &gtk4::Button) {
    let apply = apply.downgrade();
    row.connect_entry_activated(move |_| {
        if let Some(apply) = apply.upgrade().filter(|b| b.is_sensitive()) {
            apply.emit_clicked();
        }
    });
}

/// The saved name of the profile the draft calls `draft_name`, if `live`
/// has it (see [`tililix_core::config::live_profile_name`]); `None` for a
/// profile only the draft has (added or cloned, not applied yet).
fn live_counterpart(
    live: &tililix_core::Config,
    renames: &[(String, String)],
    draft_name: &str,
) -> Option<String> {
    tililix_core::config::live_profile_name(renames, draft_name)
        .filter(|name| live.profiles.contains_key(name))
}

/// Removes the profile the draft calls `draft_name` from both configs.
///
/// `live` gets only the deletion, under the profile's saved name (see
/// [`tililix_core::config::live_profile_name`]), so the draft's other edits
/// stay staged. A profile only the draft has (added or cloned, not applied
/// yet) leaves `live` alone. The rename staged for the deleted profile is
/// dropped. Nothing changes on error, e.g. for the default profile. Returns
/// the saved name, `None` for a profile only the draft had.
fn delete_from_configs(
    live: &mut tililix_core::Config,
    draft: &mut tililix_core::Config,
    renames: &mut Vec<(String, String)>,
    draft_name: &str,
) -> Result<Option<String>, String> {
    let live_name = live_counterpart(live, renames, draft_name);
    let mut next_live = live.clone();
    if let Some(live_name) = &live_name {
        next_live.delete_profile(live_name)?;
    }
    let mut next_draft = draft.clone();
    next_draft.delete_profile(draft_name)?;
    *live = next_live;
    *draft = next_draft;
    renames.retain(|(_, new)| new != draft_name);
    Ok(live_name)
}

/// Deletes `draft_name` from the live config and from the draft at once.
///
/// Panes on the deleted profile move to the default one. A profile only the
/// draft has is deleted from the draft alone. The rest of the draft stays
/// staged for a later Apply; Apply turns off when nothing is left.
fn delete_profile_now(
    app: &crate::application::Application,
    draft: &DraftState,
    draft_name: &str,
) -> Result<(), String> {
    let mut live = app.config();
    let live_name = delete_from_configs(
        &mut live,
        &mut draft.config.borrow_mut(),
        &mut draft.renames.borrow_mut(),
        draft_name,
    )?;
    if let Some(live_name) = live_name {
        let _ = app
            .workspace()
            .borrow_mut()
            .rename_profile(&live_name, &live.default_profile);
        app.apply_and_persist_config(live);
    }
    draft.recheck_dirty(&app.config());
    Ok(())
}

/// Makes the profile the draft calls `draft_name` the default at once: the
/// live config under its saved name (saved to disk), the draft under its
/// draft name. False, and nothing changes, when the profile has no live
/// counterpart (see [`live_counterpart`]).
fn set_default_now(
    app: &crate::application::Application,
    draft: &DraftState,
    draft_name: &str,
) -> bool {
    let mut live = app.config();
    let Some(live_name) = live_counterpart(&live, &draft.renames.borrow(), draft_name) else {
        return false;
    };
    if live.set_default_profile(&live_name).is_err() {
        return false;
    }
    app.apply_and_persist_config(live);
    draft.config.borrow_mut().default_profile = draft_name.to_string();
    true
}

/// Gives the live config the draft's profile order at once, under saved
/// names (pending renames undone, profiles only the draft has left out), and
/// saves it. The draft's pending state is untouched: an order is not an edit
/// waiting for Apply.
fn reorder_live_now(app: &crate::application::Application, draft: &DraftState) {
    let order = draft.config.borrow().ordered_profile_names();
    let renames = draft.renames.borrow().clone();
    let mut live = app.config();
    let live_order = tililix_core::config::live_profile_order(&order, &renames, &live.profiles);
    live.set_profile_order(live_order);
    app.apply_and_persist_config(live);
}

/// An alert asking to delete profile `name`; cancel is the default.
///
/// Confirming deletes the profile at once through [`delete_profile_now`]
/// and reopens the preferences on the profile list in place of `dialog`.
fn confirm_profile_deletion(
    app: &crate::application::Application,
    draft: &Rc<DraftState>,
    dialog: &adw::Dialog,
    name: String,
) -> adw::AlertDialog {
    let alert = adw::AlertDialog::new(
        // Translators: [dialog-heading] Preferences › Delete Profile dialog. Asks before deleting the profile. Max 40 chars.
        Some(&gettext("Delete Profile?")),
        Some(&gettext_f(
            // Translators: [dialog-body] Preferences › Delete Profile dialog. Deletion cannot be undone; keep the typographic quotes of your language. {name}: the profile's name, e.g. `work`.
            "\u{201c}{name}\u{201d} is deleted right away. Panes using it switch to the default profile.",
            &[("name", &crate::bidi::user_text(&name))],
        )),
    );
    // Translators: [dialog-response] Preferences › Apply Changes and Delete Profile dialogs. Closes the dialog and does nothing. Max 20 chars.
    alert.add_response("cancel", &gettext("Cancel"));
    // Translators: [dialog-response] Preferences › Delete Profile dialog. Deletes the profile. Max 20 chars.
    alert.add_response("delete", &gettext("Delete"));
    alert.set_response_appearance("delete", adw::ResponseAppearance::Destructive);
    alert.set_default_response(Some("cancel"));
    alert.set_close_response("cancel");

    let app = app.clone();
    let draft = Rc::clone(draft);
    let dialog = dialog.downgrade();
    alert.connect_response(None, move |_, response| {
        if response != "delete" {
            return;
        }
        if let Err(e) = delete_profile_now(&app, &draft, &name) {
            log::warn!("delete profile {name} failed: {e}");
            return;
        }
        let Some(dlg) = dialog.upgrade() else {
            return;
        };
        // The window hosting the dialog, read before closing it detaches it.
        let window = dlg
            .root()
            .and_then(|root| root.upcast::<gtk4::Widget>().downcast().ok())
            .or_else(|| app.active_window().and_downcast());
        dlg.force_close();
        if let Some(window) = window {
            show_preferences_from_draft(&window, &draft, None);
        }
    });
    alert
}

/// Builds the Profiles page: the profile groups (see [`profile_list`]) and
/// the Add Profile button below the list.
fn build_profiles_page(
    app: &crate::application::Application,
    draft: &Rc<DraftState>,
    nav: &adw::NavigationView,
    dialog: &adw::Dialog,
) -> adw::PreferencesPage {
    let page = adw::PreferencesPage::builder()
        // Translators: [label] Preferences › Page switcher. The page listing the profiles. Max 20 chars.
        .title(pgettext("preferences-page", "Profiles"))
        .icon_name("system-users-symbolic")
        .build();
    let add_button = add_profile_button(app, draft, dialog);
    profile_list::add_profile_groups(&page, &add_button, app, draft, nav, dialog);
    page
}

/// "Add Profile": adds a copy of the default profile to the draft under a
/// free name and reopens the preferences on its editor.
fn add_profile_button(
    app: &crate::application::Application,
    draft: &Rc<DraftState>,
    dialog: &adw::Dialog,
) -> gtk4::Button {
    let add_btn = gtk4::Button::builder()
        // Translators: [button] Preferences › Profiles. Creates a new profile from the default one. Max 30 chars.
        .label(gettext("Add Profile"))
        .halign(gtk4::Align::Start)
        .margin_top(12)
        .build();
    add_btn.add_css_class("pill");

    let draft_add = Rc::clone(draft);
    let dialog_weak = dialog.downgrade();
    let app_weak = app.downgrade();
    add_btn.connect_clicked(move |_| {
        let Some(app) = app_weak.upgrade() else {
            return;
        };
        let new_name;
        {
            let mut cfg = draft_add.config.borrow_mut();
            let default = cfg
                .profiles
                .get(&cfg.default_profile)
                .cloned()
                .unwrap_or_default();
            // i18n-ignore: base name of new profiles, stored in config.toml
            new_name = cfg.unique_profile_name("Profile");
            let _ = cfg.add_profile(new_name.clone(), default);
        }
        draft_add.mark_dirty();
        if let Some(dlg) = dialog_weak.upgrade() {
            dlg.force_close();
        }
        if let Some(win) = app.active_window() {
            if let Some(win) = win.downcast_ref::<crate::window::Window>() {
                show_preferences_from_draft(win, &draft_add, Some(&new_name));
            }
        }
    });
    add_btn
}

/// Records in `renames` that the editor opened on `original` renamed its
/// profile from `old` to `new`. One pair per editor session: the session's
/// own previous pair `(original, old)` is replaced, so only original→current
/// is tracked. Another profile's pair that starts at the same name (it freed
/// `original` before this profile took it) is kept.
fn record_rename(renames: &mut Vec<(String, String)>, original: &str, old: &str, new: &str) {
    renames.retain(|(saved, current)| (saved.as_str(), current.as_str()) != (original, old));
    renames.push((original.to_string(), new.to_string()));
}

/// The General group: the Name row renames the profile in the draft as the
/// text changes. A refused name turns the row red and shows the model's
/// reason as the group description until the text is valid again; the
/// profile keeps its last accepted name meanwhile. Also returns the Name row,
/// so the editor can bind Return to Apply on it.
fn build_general_group(
    profile_name: &str,
    current_name: &Rc<RefCell<String>>,
    draft: &Rc<DraftState>,
    nav: &adw::NavigationView,
) -> (adw::PreferencesGroup, adw::EntryRow) {
    let general_group = adw::PreferencesGroup::builder()
        // Translators: [group-title] Preferences › Profile › General group. Holds the profile's name. Max 40 chars.
        .title(glib::markup_escape_text(&gettext("General")).as_str())
        .build();

    let name_row = adw::EntryRow::builder()
        // Translators: [row-title] Preferences › Profile › General. The profile's name. Max 30 chars.
        .title(gettext("Name"))
        .use_markup(false)
        .build();
    name_row.set_text(profile_name);

    {
        let current_name = Rc::clone(current_name);
        let draft_name = Rc::clone(draft);
        let nav_weak = nav.downgrade();
        let original_name = profile_name.to_string();
        let group_weak = general_group.downgrade();
        name_row.connect_changed(move |row| {
            let new_name = row.text().trim().to_string();
            let old_name = current_name.borrow().clone();
            let renamed = draft_name
                .config
                .borrow_mut()
                .rename_profile_config(&old_name, &new_name);
            let reason = renamed
                .as_ref()
                .err()
                .map(|e| e.message(Lang::Ui, crate::bidi::user_text));
            if let Some(group) = group_weak.upgrade() {
                group.set_description(reason.as_deref().map(glib::markup_escape_text).as_deref());
            }
            if reason.is_some() {
                row.add_css_class("error");
            } else {
                row.remove_css_class("error");
            }
            draft_name.set_refused(reason.is_some());
            if renamed.is_err() || new_name == old_name {
                return;
            }
            record_rename(
                &mut draft_name.renames.borrow_mut(),
                &original_name,
                &old_name,
                &new_name,
            );
            *current_name.borrow_mut() = new_name.clone();
            draft_name.follow_rename(&old_name, &new_name);
            draft_name.mark_dirty();
            if let Some(nav) = nav_weak.upgrade() {
                if let Some(page) = nav.visible_page() {
                    page.set_title(&new_name);
                }
            }
        });
    }

    general_group.add(&name_row);
    (general_group, name_row)
}

/// Builds a profile editor subpage with grouped settings and deferred-apply.
fn build_profile_editor(
    profile_name: &str,
    config: &tililix_core::Config,
    app: &crate::application::Application,
    draft: &Rc<DraftState>,
    nav: &adw::NavigationView,
    dialog: &adw::Dialog,
) -> adw::NavigationPage {
    let profile = config
        .profiles
        .get(profile_name)
        .cloned()
        .unwrap_or_default();
    let is_default = profile_name == config.default_profile;

    let current_name: Rc<RefCell<String>> = Rc::new(RefCell::new(profile_name.to_string()));

    let prefs_page = adw::PreferencesPage::new();

    // Fix #8: removed the Default Profile switch — the star button in the
    // list page handles this now.
    let (general_group, name_row) = build_general_group(profile_name, &current_name, draft, nav);
    prefs_page.add(&general_group);

    let list_features: FeatureLister = Rc::new(|widget: &gtk4::Widget, family: &str| {
        tililix_render::font::features::available_features(&widget.pango_context(), family)
    });
    prefs_page.add(&build_font_group(
        &profile,
        &current_name,
        draft,
        &app.themes(),
        list_features,
        font_picker::chooser(),
    ));

    // ── Appearance group ─────────────────────────────────────────────
    let appearance_group = adw::PreferencesGroup::builder()
        // Translators: [group-title] Preferences › Profile › Appearance group. Colours and cursor of a profile. Max 40 chars.
        .title(glib::markup_escape_text(&gettext("Appearance")).as_str())
        .build();

    // Color Scheme combo with palette preview in the dropdown.
    let themes = app.themes();
    let choices = scheme_choices(&themes);
    let labels: Vec<&str> = choices.iter().map(|(_, label)| label.as_str()).collect();
    let scheme_list = gtk4::StringList::new(&labels);
    let scheme_row = adw::ComboRow::new();
    scheme_row.set_use_markup(false);
    // Translators: [row-title] Preferences › Profile › Appearance. Picks the profile's colour scheme. Max 30 chars.
    scheme_row.set_title(&gettext("Color Scheme"));
    // Translators: [row-subtitle] Preferences › Profile › Color Scheme. Explains the row.
    scheme_row.set_subtitle(&gettext("The color palette for this terminal."));
    scheme_row.set_model(Some(&scheme_list));
    // A profile naming a theme the folder lacks resolves to tililix: show that.
    let selected = choices
        .iter()
        .position(|(slug, _)| *slug == profile.color_scheme)
        .or_else(|| {
            choices
                .iter()
                .position(|(slug, _)| slug == tililix_core::DEFAULT_SCHEME)
        });
    if let Some(idx) = selected {
        scheme_row.set_selected(idx as u32);
    }

    let factory = theme_list_factory(Rc::new(choices.clone()), Rc::clone(&themes));
    scheme_row.set_list_factory(Some(&factory));

    {
        let current_name = Rc::clone(&current_name);
        let picked_choices = choices.clone();
        let draft_scheme = Rc::clone(draft);
        scheme_row.connect_selected_notify(move |row| {
            let idx = row.selected() as usize;
            if let Some((slug, _)) = picked_choices.get(idx) {
                let name = current_name.borrow().clone();
                if let Some(p) = draft_scheme.config.borrow_mut().profiles.get_mut(&name) {
                    p.color_scheme = slug.clone();
                }
                draft_scheme.mark_dirty();
            }
        });
    }

    appearance_group.add(&scheme_row);

    // Cursor Shape combo — Fix #7: add subtitle.
    let cursor_labels = [
        // Translators: [option] Preferences › Profile › Cursor Shape. A filled box over the character. Lowercase in English like the config value; translate as a plain noun. Max 20 chars.
        gettext("block"),
        // Translators: [option] Preferences › Profile › Cursor Shape. A thin vertical line before the character. Lowercase in English like the config value. Max 20 chars.
        gettext("bar"),
        // Translators: [option] Preferences › Profile › Cursor Shape. A line under the character. Lowercase in English like the config value. Max 20 chars.
        gettext("underline"),
    ];
    let cursor_list =
        gtk4::StringList::new(&cursor_labels.iter().map(String::as_str).collect::<Vec<_>>());
    let cursor_row = adw::ComboRow::new();
    cursor_row.set_use_markup(false);
    // Translators: [row-title] Preferences › Profile › Appearance. Picks how the text cursor is drawn. Max 30 chars.
    cursor_row.set_title(&gettext("Cursor Shape"));
    // Translators: [row-subtitle] Preferences › Profile › Cursor Shape. Explains the row.
    cursor_row.set_subtitle(&gettext("How the text cursor appears."));
    cursor_row.set_model(Some(&cursor_list));
    let cursor_idx = match profile.cursor_style {
        tililix_core::CursorStyle::Block => 0,
        tililix_core::CursorStyle::Bar => 1,
        tililix_core::CursorStyle::Underline => 2,
        _ => 1,
    };
    cursor_row.set_selected(cursor_idx);

    {
        let current_name = Rc::clone(&current_name);
        let draft_cursor = Rc::clone(draft);
        cursor_row.connect_selected_notify(move |row| {
            let style = match row.selected() {
                0 => tililix_core::CursorStyle::Block,
                2 => tililix_core::CursorStyle::Underline,
                _ => tililix_core::CursorStyle::Bar,
            };
            let name = current_name.borrow().clone();
            if let Some(p) = draft_cursor.config.borrow_mut().profiles.get_mut(&name) {
                p.cursor_style = style;
            }
            draft_cursor.mark_dirty();
        });
    }

    appearance_group.add(&cursor_row);

    // Context Tint Strength — Fix #7: add subtitle.
    let tint_row = adw::ActionRow::builder()
        // Translators: [row-title] Preferences › Profile › Appearance. A slider for how much a tab's colour tints the pane. Max 30 chars.
        .title(gettext("Context Tint Strength"))
        // Translators: [row-subtitle] Preferences › Profile › Context Tint Strength. Explains the slider.
        .subtitle(gettext("How strongly a tab color tints the background."))
        .use_markup(false)
        .build();
    let tint_scale = whole_percent_scale(
        f64::from(profile.context_tint),
        f64::from(tililix_core::DEFAULT_CONTEXT_TINT),
        240,
    );

    {
        let current_name = Rc::clone(&current_name);
        let draft_tint = Rc::clone(draft);
        connect_user_change(&tint_scale, move |_, value| {
            let name = current_name.borrow().clone();
            if let Some(p) = draft_tint.config.borrow_mut().profiles.get_mut(&name) {
                p.context_tint = value as f32;
            }
            draft_tint.mark_dirty();
        });
    }

    tint_row.add_suffix(&tint_scale);
    appearance_group.add(&tint_row);
    prefs_page.add(&appearance_group);

    // ── Shell group — Fix #7: add subtitles ──────────────────────────
    let shell_group = adw::PreferencesGroup::builder()
        // Translators: [group-title] Preferences › Profile › Shell group. The program a profile starts and where. Max 40 chars.
        .title(glib::markup_escape_text(&gettext("Shell")).as_str())
        .build();

    let shell_row = adw::EntryRow::builder()
        // Translators: [row-title] Preferences › Profile › Shell. The command line run in new panes; empty means the login shell. Max 30 chars.
        .title(gettext("Command"))
        .use_markup(false)
        .build();
    if !profile.shell.is_empty() {
        shell_row.set_text(&profile.shell);
    }
    shell_row.set_input_purpose(gtk4::InputPurpose::Terminal);

    {
        let current_name = Rc::clone(&current_name);
        let draft_shell = Rc::clone(draft);
        shell_row.connect_changed(move |row| {
            let name = current_name.borrow().clone();
            let cmd = row.text().to_string();
            if let Some(p) = draft_shell.config.borrow_mut().profiles.get_mut(&name) {
                p.shell = cmd;
            }
            draft_shell.mark_dirty();
        });
    }

    shell_group.add(&shell_row);

    let cwd_row = adw::EntryRow::builder()
        // Translators: [row-title] Preferences › Profile › Shell. The folder new panes start in. Max 30 chars.
        .title(gettext("Working Directory"))
        .use_markup(false)
        .build();
    if !profile.working_directory.is_empty() {
        cwd_row.set_text(&profile.working_directory);
    }

    {
        let current_name = Rc::clone(&current_name);
        let draft_cwd = Rc::clone(draft);
        cwd_row.connect_changed(move |row| {
            let name = current_name.borrow().clone();
            let dir = row.text().to_string();
            if let Some(p) = draft_cwd.config.borrow_mut().profiles.get_mut(&name) {
                p.working_directory = dir;
            }
            draft_cwd.mark_dirty();
        });
    }

    shell_group.add(&cwd_row);
    prefs_page.add(&shell_group);

    // ── Terminal group — Fix #7: add subtitle ────────────────────────
    let terminal_group = adw::PreferencesGroup::builder()
        // Translators: [group-title] Preferences › Profile › Terminal group. Scrollback settings of a profile. Max 40 chars.
        .title(glib::markup_escape_text(&pgettext("preferences", "Terminal")).as_str())
        .build();

    let scrollback_adj = gtk4::Adjustment::new(
        profile.scrollback_lines as f64,
        0.0,
        500_000.0,
        1000.0,
        10_000.0,
        0.0,
    );
    let scrollback_row = adw::SpinRow::new(Some(&scrollback_adj), 1.0, 0);
    scrollback_row.set_use_markup(false);
    // Translators: [row-title] Preferences › Profile › Terminal. Names the scrollback size field. Max 30 chars.
    scrollback_row.set_title(&gettext("Scrollback Lines"));
    scrollback_row.set_subtitle(&gettext(
        // Translators: [row-subtitle] Preferences › Profile › Scrollback Lines. "0" is typed as a digit and means no line limit. "GiB" is a unit of memory (gibibytes).
        "Lines of history kept in memory. 0 for unlimited, up to 1 GiB per pane.",
    ));
    scrollback_row.set_numeric(true);

    {
        let current_name = Rc::clone(&current_name);
        let draft_scroll = Rc::clone(draft);
        scrollback_row.connect_value_notify(move |row| {
            let name = current_name.borrow().clone();
            if let Some(p) = draft_scroll.config.borrow_mut().profiles.get_mut(&name) {
                p.scrollback_lines = row.value() as usize;
            }
            draft_scroll.mark_dirty();
        });
    }
    {
        let draft_edit = Rc::clone(draft);
        scrollback_row.connect_changed(move |_| {
            draft_edit.mark_dirty();
        });
    }

    terminal_group.add(&scrollback_row);
    prefs_page.add(&terminal_group);
    prefs_page.add(&build_notifications_group(&profile, &current_name, draft));
    prefs_page.add(&build_bell_group(&profile, &current_name, draft));
    // Shaders last: an optional effect, after everything that shapes the terminal itself.
    prefs_page.add(&shaders::build_shaders_group(
        &profile,
        &current_name,
        draft,
        shaders::status_source(),
    ));

    // ── Bottom actions ───────────────────────────────────────────────
    let actions_group = adw::PreferencesGroup::new();
    let actions_box = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Horizontal)
        .spacing(12)
        .halign(gtk4::Align::Center)
        .margin_top(12)
        .build();

    let clone_btn = gtk4::Button::builder()
        // Translators: [button] Preferences › Profile editor. Copies this profile under a new name. Max 30 chars.
        .label(gettext("Clone Profile"))
        .build();
    clone_btn.add_css_class("pill");

    {
        let current_name = Rc::clone(&current_name);
        let draft_clone = Rc::clone(draft);
        let dialog_weak = dialog.downgrade();
        let app_clone = app.clone();
        clone_btn.connect_clicked(move |_| {
            let old_name = current_name.borrow().clone();
            let new_name;
            {
                let mut cfg = draft_clone.config.borrow_mut();
                new_name = match cfg.clone_profile(&old_name) {
                    Ok(n) => n,
                    Err(e) => {
                        log::warn!("clone profile failed: {e}");
                        return;
                    }
                };
            }
            draft_clone.mark_dirty();
            if let Some(dlg) = dialog_weak.upgrade() {
                dlg.force_close();
            }
            if let Some(win) = app_clone.active_window() {
                if let Some(win) = win.downcast_ref::<crate::window::Window>() {
                    show_preferences_from_draft(win, &draft_clone, Some(&new_name));
                }
            }
        });
    }

    actions_box.append(&clone_btn);

    let delete_btn = gtk4::Button::builder()
        // Translators: [button] Preferences › Profile editor. Deletes this profile after asking. Max 30 chars.
        .label(gettext("Delete Profile"))
        .build();
    delete_btn.add_css_class("pill");
    delete_btn.add_css_class("destructive-action");
    if is_default {
        delete_btn.set_sensitive(false);
    }

    {
        let current_name = Rc::clone(&current_name);
        let draft_del = Rc::clone(draft);
        let dialog_weak = dialog.downgrade();
        let app_del = app.clone();
        delete_btn.connect_clicked(move |btn| {
            let Some(dlg) = dialog_weak.upgrade() else {
                return;
            };
            let name = current_name.borrow().clone();
            confirm_profile_deletion(&app_del, &draft_del, &dlg, name).present(Some(btn));
        });
    }

    actions_box.append(&delete_btn);
    actions_group.add(&actions_box);
    prefs_page.add(&actions_group);

    // Wrap in a ToolbarView with a header bar so the back button appears.
    let toolbar = adw::ToolbarView::new();
    let header = adw::HeaderBar::new();
    header.set_show_end_title_buttons(false);

    // Back asks about unapplied edits first, so the page can't pop on its
    // own (back button, Escape, swipe): ours replaces the header's.
    let back = gtk4::Button::from_icon_name("go-previous-symbolic");
    // Translators: [tooltip] Preferences › Profile editor › Back button. Returns to the profile list. Also the accessible name. Max 40 chars.
    let back_label = gettext("Back");
    back.set_tooltip_text(Some(&back_label));
    back.update_property(&[gtk4::accessible::Property::Label(&back_label)]);
    header.pack_start(&back);
    let go_back: Rc<dyn Fn()> = {
        let app = app.clone();
        let draft = Rc::clone(draft);
        let nav = nav.downgrade();
        let dialog = dialog.downgrade();
        Rc::new(move || {
            let Some(nav) = nav.upgrade() else {
                return;
            };
            let nav_leave = nav.downgrade();
            let dialog = dialog.clone();
            let app_leave = app.clone();
            let draft_leave = Rc::clone(&draft);
            ask_about_unapplied(nav.upcast_ref(), &app, &draft, move |discarded| {
                if !discarded {
                    if let Some(nav) = nav_leave.upgrade() {
                        nav.pop();
                    }
                    return;
                }
                // The profile list may show profiles the discard removed or
                // renamed: rebuild the dialog on the reverted draft.
                let Some(dlg) = dialog.upgrade() else {
                    return;
                };
                let window = dlg
                    .root()
                    .and_then(|root| root.upcast::<gtk4::Widget>().downcast().ok())
                    .or_else(|| app_leave.active_window().and_downcast());
                dlg.force_close();
                if let Some(window) = window {
                    show_preferences_from_draft(&window, &draft_leave, None);
                }
            });
        })
    };
    {
        let go_back = Rc::clone(&go_back);
        back.connect_clicked(move |_| go_back());
    }

    // Apply button on the subpage header.
    // Translators: [button] Preferences › Profile editor. Saves the edited profile. Max 20 chars.
    let subpage_apply = gtk4::Button::with_label(&pgettext("preferences", "Apply"));
    subpage_apply.add_css_class("suggested-action");
    draft.register_apply_button(&subpage_apply);
    {
        let draft_c = Rc::clone(draft);
        let app_c = app.clone();
        subpage_apply.connect_clicked(move |_| {
            draft_c.commit(&app_c);
        });
    }
    header.pack_end(&subpage_apply);
    for row in [&name_row, &shell_row, &cwd_row] {
        apply_on_entry_activated(row, &subpage_apply);
    }

    toolbar.add_top_bar(&header);
    toolbar.add_top_bar(&save_error_banner(app));
    toolbar.set_content(Some(&prefs_page));

    // Ctrl+S and Return trigger Apply.
    let apply_for_enter = subpage_apply.clone();
    let ctrl_s = gtk4::Shortcut::new(
        gtk4::ShortcutTrigger::parse_string("<Ctrl>s"),
        Some(gtk4::CallbackAction::new(move |_, _| {
            subpage_apply.emit_clicked();
            glib::Propagation::Stop
        })),
    );
    let enter = gtk4::Shortcut::new(
        // i18n-ignore: GTK shortcut trigger
        gtk4::ShortcutTrigger::parse_string("Return"),
        Some(gtk4::CallbackAction::new(move |_, _| {
            if apply_for_enter.is_sensitive() {
                apply_for_enter.emit_clicked();
            }
            glib::Propagation::Stop
        })),
    );
    let escape = gtk4::Shortcut::new(
        // i18n-ignore: GTK shortcut trigger
        gtk4::ShortcutTrigger::parse_string("Escape"),
        Some(gtk4::CallbackAction::new(move |_, _| {
            go_back();
            glib::Propagation::Stop
        })),
    );
    let sc = gtk4::ShortcutController::new();
    sc.set_scope(gtk4::ShortcutScope::Local);
    sc.add_shortcut(ctrl_s);
    sc.add_shortcut(enter);
    sc.add_shortcut(escape);
    toolbar.add_controller(sc);

    let page = adw::NavigationPage::new(&toolbar, profile_name);
    page.set_can_pop(false);
    // A refusal holds Apply off only while its field is on screen; the
    // editor is rebuilt from the draft, with its accepted name, next time.
    {
        let draft = Rc::clone(draft);
        page.connect_hidden(move |_| draft.set_refused(false));
    }
    {
        let draft = Rc::clone(draft);
        let name_row = name_row.downgrade();
        page.connect_shown(move |_| {
            if let Some(row) = name_row.upgrade() {
                draft.set_refused(row.has_css_class("error"));
            }
        });
    }
    page
}

/// Edits the profile named in `current_name` in the draft and enables Apply.
type ProfileEdit = Rc<dyn Fn(&dyn Fn(&mut tililix_core::Profile))>;

/// The [`ProfileEdit`] for the profile named in `current_name`.
fn profile_editor(current_name: &Rc<RefCell<String>>, draft: &Rc<DraftState>) -> ProfileEdit {
    let current_name = Rc::clone(current_name);
    let draft = Rc::clone(draft);
    Rc::new(move |change: &dyn Fn(&mut tililix_core::Profile)| {
        let name = current_name.borrow().clone();
        if let Some(p) = draft.config.borrow_mut().profiles.get_mut(&name) {
            change(p);
        }
        draft.mark_dirty();
    })
}

/// What a font chooser picked. A `None` weight leaves the profile's normal weight to its
/// family's style word (else 400), and its bold weight at 700.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct FontChoice {
    pub(crate) family: String,
    pub(crate) weight: Option<u16>,
    pub(crate) bold_weight: Option<u16>,
}

/// Opens a chooser over `parent` for the draft `profile`, previewed with `scheme`; calls
/// `done` once on Select, never on Cancel.
pub(crate) type FontChooser = Rc<
    dyn Fn(
        &gtk4::Widget,
        &tililix_core::Profile,
        &tililix_core::ColorScheme,
        Box<dyn FnOnce(FontChoice)>,
    ),
>;

/// The profile's "Font" group: the Font row, which opens `choose_font`; Size; the Ligatures
/// switch; and one row per character or sequence the chosen family can restyle,
/// listed again when the family changes. Stored switches the family lacks stay in the profile,
/// hidden, and show again with a family that has them. Edits go to the draft until Apply.
/// The chooser previews in the draft profile's theme, looked up in `themes`.
fn build_font_group(
    profile: &tililix_core::Profile,
    current_name: &Rc<RefCell<String>>,
    draft: &Rc<DraftState>,
    themes: &Rc<tililix_core::ThemeLibrary>,
    list_features: FeatureLister,
    choose_font: FontChooser,
) -> adw::PreferencesGroup {
    let group = adw::PreferencesGroup::builder()
        // Translators: [group-title] Preferences › Profile › Font group. Typeface, ligatures and font features of a profile. Max 40 chars.
        .title(glib::markup_escape_text(&pgettext("preferences", "Font")).as_str())
        .build();
    let edit = profile_editor(current_name, draft);

    let features_row = adw::ExpanderRow::builder()
        // Translators: [row-title] Preferences › Profile › Font. Opens the list of the font's optional glyph styles. Max 30 chars.
        .title(gettext("Font Features"))
        .use_markup(false)
        .expanded(false)
        .build();
    let refresh: Rc<dyn Fn(&str)> = {
        let (group, features_row) = (group.downgrade(), features_row.downgrade());
        let (draft, current_name, edit) =
            (Rc::clone(draft), Rc::clone(current_name), Rc::clone(&edit));
        let shown: ShownFeatures = Rc::default();
        let listed_family: RefCell<Option<String>> = RefCell::default();
        Rc::new(move |family: &str| {
            if listed_family.borrow().as_deref() == Some(family) {
                return;
            }
            let (Some(group), Some(features_row)) = (group.upgrade(), features_row.upgrade())
            else {
                return;
            };
            listed_family.replace(Some(family.to_owned()));
            let stored = draft
                .config
                .borrow()
                .profiles
                .get(current_name.borrow().as_str())
                .map(|p| p.font_features.clone())
                .unwrap_or_default();
            let available = list_features(group.upcast_ref(), family);
            font_features::fill(&features_row, &shown, family, &available, &stored, &edit);
        })
    };

    let font_row = adw::ActionRow::builder()
        // Translators: [row-title] Preferences › Profile › Font. Opens the font picker for the typeface, size and weights. Max 30 chars.
        .title(gettext("Font"))
        .use_markup(false)
        .activatable(true)
        .build();
    font_row.add_suffix(&gtk4::Image::from_icon_name("go-next-symbolic"));
    let show_font: Rc<dyn Fn()> = {
        let row = font_row.downgrade();
        let (draft, current_name) = (Rc::clone(draft), Rc::clone(current_name));
        Rc::new(move || {
            let Some(row) = row.upgrade() else {
                return;
            };
            let profile = draft
                .config
                .borrow()
                .profiles
                .get(current_name.borrow().as_str())
                .cloned();
            if let Some(profile) = profile {
                row.set_subtitle(&font_row_subtitle(row.upcast_ref(), &profile));
            }
        })
    };
    {
        let (draft, current_name) = (Rc::clone(draft), Rc::clone(current_name));
        let (edit, refresh, show_font) =
            (Rc::clone(&edit), Rc::clone(&refresh), Rc::clone(&show_font));
        let themes = Rc::clone(themes);
        font_row.connect_activated(move |row| {
            // Cloned out first: a chooser may answer at once, and its edit borrows the draft.
            let opened = {
                let config = draft.config.borrow();
                config
                    .profiles
                    .get(current_name.borrow().as_str())
                    .map(|p| {
                        let (scheme, _) = tililix_core::color_scheme::resolve_color_scheme(
                            &p.color_scheme,
                            &themes,
                        );
                        (p.clone(), scheme.clone())
                    })
            };
            let Some((profile, scheme)) = opened else {
                return;
            };
            let (edit, refresh, show_font) =
                (Rc::clone(&edit), Rc::clone(&refresh), Rc::clone(&show_font));
            choose_font(
                row.upcast_ref(),
                &profile,
                &scheme,
                Box::new(move |choice: FontChoice| {
                    edit(&|p| {
                        p.font_family = choice.family.clone();
                        p.font_weight = choice.weight;
                        p.font_bold_weight = choice.bold_weight;
                    });
                    refresh(&choice.family);
                    show_font();
                }),
            );
        });
    }
    // A rebuilt catalogue (fonts installed, monospace results) can change the subtitle.
    // The subscription lives until the row is destroyed.
    let subscription = RefCell::new(Some(crate::font_catalog::subscribe({
        let show_font = Rc::clone(&show_font);
        move || show_font()
    })));
    font_row.connect_destroy(move |_| drop(subscription.take()));
    show_font();
    group.add(&font_row);

    let size_row = font_size_row(profile.font_size);
    {
        let (edit, draft, current_name) =
            (Rc::clone(&edit), Rc::clone(draft), Rc::clone(current_name));
        size_row.connect_value_notify(move |row| {
            let size = row.value();
            let changed = draft
                .config
                .borrow()
                .profiles
                .get(current_name.borrow().as_str())
                .is_some_and(|p| size_edited(p.font_size, size));
            if changed {
                edit(&|p| p.font_size = size);
            }
        });
    }
    group.add(&size_row);

    let ligatures_row = adw::SwitchRow::builder()
        // Translators: [row-title] Preferences › Profile › Font. A switch that joins character sequences into one glyph. Max 30 chars.
        .title(gettext("Ligatures"))
        .subtitle(gettext(
            // Translators: [row-subtitle] Preferences › Profile › Ligatures. Keep "->" and "!=" as written: they are code.
            "Join character sequences such as -> and != into one symbol.",
        ))
        .use_markup(false)
        .active(profile.ligatures)
        .build();
    {
        let edit = Rc::clone(&edit);
        ligatures_row.connect_active_notify(move |row| {
            let on = row.is_active();
            edit(&|p| p.ligatures = on);
        });
    }
    group.add(&ligatures_row);
    group.add(&features_row);
    refresh(&profile.font_family);
    group
}

/// Decimals the Size field shows.
const SIZE_DIGITS: u32 = 2;

/// CSS class of [`font_size_row`]'s row, so tests can tell it apart.
pub(crate) const FONT_SIZE_ROW_CLASS: &str = "tililix-font-size";

/// The font Size row, shared by Preferences and the first-run setup so both look and behave
/// alike: points within the config's bounds, half-point steps, [`SIZE_DIGITS`] decimals
/// (one would round a stored 10.25 the first time GTK re-reads the field). The caller
/// connects `value` and adds it to a boxed list.
pub(crate) fn font_size_row(points: f64) -> adw::SpinRow {
    let row = adw::SpinRow::builder()
        // Translators: [row-title] Preferences › Profile › Font, and First-run setup › Font step. The font size, in points. Max 20 chars.
        .title(gettext("Size"))
        .use_markup(false)
        .adjustment(&gtk4::Adjustment::new(
            points,
            tililix_core::MIN_FONT_SIZE,
            tililix_core::MAX_FONT_SIZE,
            0.5,
            1.0,
            0.0,
        ))
        .digits(SIZE_DIGITS)
        .build();
    // Added, not set: setting `css-classes` would drop the row's own classes.
    row.add_css_class(FONT_SIZE_ROW_CLASS);
    row
}

/// Whether the Size field's value `shown` edits the `stored` size. GTK re-reads the field
/// (focus out, Enter) and parses what it shows, so a stored size finer than the shown
/// decimals (10.125 shown as 10.12) comes back rounded without an edit: a value within half
/// a shown step of the stored one is the stored size, and must not mark the draft dirty.
fn size_edited(stored: f64, shown: f64) -> bool {
    let half_step = 0.5 * 10f64.powi(-(SIZE_DIGITS as i32));
    (stored - shown).abs() > half_step + 1e-9
}

/// Where the profile's family stands, for the Font row's subtitle.
#[derive(Debug, Clone, Copy)]
enum FontStatus<'a> {
    /// `monospace`: fontconfig's choice is `resolved`.
    System {
        resolved: &'a str,
    },
    Listed(&'a tililix_render::font::catalog::CatalogEntry),
    /// No catalogue entry: fontconfig substitutes `resolved`.
    Missing {
        resolved: &'a str,
    },
}

/// The Font row's subtitle: the font, then " · " and the normal weight's label as the
/// picker's drop-downs name it (the face's style name, else the number). The label is left
/// out for an implicit 400. Font names lose their control and format characters (then are
/// bidi-isolated in a right-to-left UI) where they enter the text; the translated words around
/// them stay whole. Show the result as plain text, never markup.
fn font_subtitle(profile: &tililix_core::Profile, status: FontStatus<'_>) -> String {
    let normal = tililix_render::font::weight::FaceWeights::resolve(
        &profile.font_family,
        profile.font_weight,
        profile.font_bold_weight,
    )
    .normal;
    let font = match status {
        FontStatus::System { resolved } => gettext_f(
            // Translators: [row-subtitle] Preferences › Profile › Font row. The profile uses the system's monospace font. {name}: the translated “System monospace font”. {resolved}: the font the system picks, e.g. `DejaVu Sans Mono`. Max 60 chars.
            "{name} ({resolved})",
            &[
                ("name", &gettext(font_picker::SYSTEM_TITLE)),
                ("resolved", &crate::bidi::user_text(resolved)),
            ],
        ),
        FontStatus::Listed(entry) => tililix_render::text::display_safe(&entry.name),
        FontStatus::Missing { resolved } => gettext_f(
            // Translators: [row-subtitle] Preferences › Profile › Font row. The profile's font is not installed, so the system picks another. {family}: the font the profile names, e.g. `Fira Code`. {resolved}: the font used instead, e.g. `DejaVu Sans Mono`. Max 60 chars.
            "{family} — not installed, using {resolved}",
            &[
                ("family", &crate::bidi::user_text(&profile.font_family)),
                ("resolved", &crate::bidi::user_text(resolved)),
            ],
        ),
    };
    if profile.font_weight.is_none() && normal == tililix_core::profile::DEFAULT_FONT_WEIGHT {
        return font;
    }
    let entry = match status {
        FontStatus::Listed(entry) => Some(entry),
        FontStatus::System { .. } | FontStatus::Missing { .. } => None,
    };
    let label = font_picker::weight_label(entry, normal);
    format!("{font} \u{b7} {label}")
}

/// [`font_subtitle`] for `profile` against the live catalogue. `widget`'s Pango context
/// resolves `monospace` and missing families as fontconfig does for the UI.
fn font_row_subtitle(widget: &gtk4::Widget, profile: &tililix_core::Profile) -> String {
    let family = profile.font_family.as_str();
    if tililix_render::font::catalog::is_system_monospace(family) {
        let resolved = resolved_family(widget, family);
        return font_subtitle(
            profile,
            FontStatus::System {
                resolved: &resolved,
            },
        );
    }
    let catalog = crate::font_catalog::catalog();
    match catalog
        .lookup(family)
        .and_then(|i| catalog.entries().get(i))
    {
        Some(entry) => font_subtitle(profile, FontStatus::Listed(entry)),
        None => {
            let resolved = resolved_family(widget, family);
            font_subtitle(
                profile,
                FontStatus::Missing {
                    resolved: &resolved,
                },
            )
        }
    }
}

/// The family fontconfig loads for `family`. The string is passed whole, as the renderer
/// passes it. Falls back to `family` itself when nothing loads.
fn resolved_family(widget: &gtk4::Widget, family: &str) -> String {
    let mut desc = gtk4::pango::FontDescription::new();
    desc.set_family(family);
    desc.set_size(12 * gtk4::pango::SCALE);
    widget
        .pango_context()
        .load_font(&desc)
        .and_then(|font| font.describe().family())
        .map_or_else(|| family.to_owned(), |f| f.to_string())
}

/// Edits one profile's notification settings in the draft and enables Apply.
type NotificationEdit = Rc<dyn Fn(&dyn Fn(&mut tililix_core::notify::NotificationSettings))>;

/// The [`NotificationEdit`] for the profile named in `current_name`.
fn notification_editor(
    current_name: &Rc<RefCell<String>>,
    draft: &Rc<DraftState>,
) -> NotificationEdit {
    let current_name = Rc::clone(current_name);
    let draft = Rc::clone(draft);
    Rc::new(
        move |change: &dyn Fn(&mut tililix_core::notify::NotificationSettings)| {
            let name = current_name.borrow().clone();
            if let Some(p) = draft.config.borrow_mut().profiles.get_mut(&name) {
                change(&mut p.notifications);
            }
            draft.mark_dirty();
        },
    )
}

/// The profile's "Bell" group: sound, flash and indicator, edited in the draft.
fn build_bell_group(
    profile: &tililix_core::Profile,
    current_name: &Rc<RefCell<String>>,
    draft: &Rc<DraftState>,
) -> adw::PreferencesGroup {
    let bell = &profile.notifications.bell;
    let group = adw::PreferencesGroup::builder()
        // Translators: [group-title] Preferences › Profile › Bell group. What happens when a program rings the terminal bell. Max 40 chars.
        .title(glib::markup_escape_text(&pgettext("preferences", "Bell")).as_str())
        .build();
    let edit = notification_editor(current_name, draft);

    let sound = {
        let edit = Rc::clone(&edit);
        crate::sound_picker::SoundPicker::new(
            // Translators: [row-title] Preferences › Profile › Bell. The sound the bell plays. Max 30 chars.
            &gettext("Sound"),
            tililix_core::notify::SoundUse::Bell,
            &bell.sound,
            &draft.themes(),
            move |sound| edit(&|n| n.bell.sound = sound.clone()),
        )
    };
    group.add(sound.row());

    let flash_row = bell_flash_row(bell.flash);
    {
        let edit = Rc::clone(&edit);
        flash_row.connect_active_notify(move |row| {
            let on = row.is_active();
            edit(&|n| n.bell.flash = on);
        });
    }
    group.add(&flash_row);

    let indicator_row = adw::SwitchRow::builder()
        // Translators: [row-title] Preferences › Profile › Bell. A switch that marks a pane that rang the bell. Max 30 chars.
        .title(gettext("Show Indicator"))
        // Translators: [row-subtitle] Preferences › Profile › Show Indicator. Explains what the mark looks like.
        .subtitle(gettext("Tint the pane header and mark its tab."))
        .use_markup(false)
        .active(bell.indicator)
        .build();
    {
        let edit = Rc::clone(&edit);
        indicator_row.connect_active_notify(move |row| {
            let on = row.is_active();
            edit(&|n| n.bell.indicator = on);
        });
    }
    group.add(&indicator_row);
    group
}

/// The profile's "Notifications" group: the program notification and progress
/// switches, the notification sound and whether in-window toasts play it. Edits go to the draft until Apply,
/// like every other field; Preview plays at once.
fn build_notifications_group(
    profile: &tililix_core::Profile,
    current_name: &Rc<RefCell<String>>,
    draft: &Rc<DraftState>,
) -> adw::PreferencesGroup {
    use tililix_core::notify::SoundUse;

    let settings = &profile.notifications;
    let group = adw::PreferencesGroup::builder()
        // Translators: [group-title] Preferences › Profile › Notifications group and General › Notifications group. Notifications that programs send. Max 40 chars.
        .title(glib::markup_escape_text(&gettext("Notifications")).as_str())
        .build();

    let edit = notification_editor(current_name, draft);
    let desktop_row = adw::SwitchRow::builder()
        // Translators: [row-title] Preferences › Profile › Notifications. A switch for notifications that programs send. Max 30 chars.
        .title(gettext("Program Notifications"))
        // Translators: [row-subtitle] Preferences › Profile › Program Notifications. Keep “OSC 9/777” as written: escape sequence names.
        .subtitle(gettext("Notifications sent by programs (OSC 9/777)"))
        .use_markup(false)
        .active(settings.desktop)
        .build();
    {
        let edit = Rc::clone(&edit);
        desktop_row.connect_active_notify(move |row| {
            let on = row.is_active();
            edit(&|n| n.desktop = on);
        });
    }
    group.add(&desktop_row);

    let progress_row = adw::SwitchRow::builder()
        // Translators: [row-title] Preferences › Profile › Notifications. A switch for progress that programs report. Max 30 chars.
        .title(gettext("Progress"))
        // Translators: [row-subtitle] Preferences › Profile › Progress. Keep “OSC 9;4” as written: an escape sequence name.
        .subtitle(gettext("Show progress that programs report (OSC 9;4)."))
        .use_markup(false)
        .active(settings.progress)
        .build();
    {
        let edit = Rc::clone(&edit);
        progress_row.connect_active_notify(move |row| {
            let on = row.is_active();
            edit(&|n| n.progress = on);
        });
    }

    let sound = {
        let edit = Rc::clone(&edit);
        crate::sound_picker::SoundPicker::new(
            // Translators: [row-title] Preferences › Profile › Notifications. The sound a notification plays. Max 30 chars.
            &gettext("Notification Sound"),
            SoundUse::Notification,
            &settings.sound,
            &draft.themes(),
            move |sound| edit(&|n| n.sound = sound.clone()),
        )
    };
    let in_window_sound_row = adw::SwitchRow::builder()
        // Translators: [row-title] Preferences › Profile › Notifications. A switch: notifications shown inside the window play the sound too. Max 50 chars.
        .title(gettext("Play Sound for In-Window Notifications"))
        .subtitle(gettext(
            // Translators: [row-subtitle] Preferences › Profile › Play Sound for In-Window Notifications. Explains the switch.
            "Notifications shown inside Tililix play the notification sound too",
        ))
        .use_markup(false)
        .active(settings.in_window_sound)
        .build();
    {
        let edit = Rc::clone(&edit);
        in_window_sound_row.connect_active_notify(move |row| {
            let on = row.is_active();
            edit(&|n| n.in_window_sound = on);
        });
    }

    group.add(sound.row());
    group.add(&in_window_sound_row);
    group.add(&progress_row);
    group
}

/// The "Notification Position" combo's label for `position`: screen sides, also in RTL.
fn toast_position_label(position: tililix_core::notify::ToastPosition) -> String {
    use tililix_core::notify::ToastPosition;
    match position {
        // Translators: [option, physical] Preferences › General › Notification Position. The window's top-left corner, also in right-to-left languages. Max 30 chars.
        ToastPosition::TopLeft => gettext("Top Left"),
        // Translators: [option] Preferences › General › Notification Position. Centred along the window's top edge. Max 30 chars.
        ToastPosition::TopCenter => gettext("Top Center"),
        // Translators: [option, physical] Preferences › General › Notification Position. The window's top-right corner, also in right-to-left languages. Max 30 chars.
        ToastPosition::TopRight => gettext("Top Right"),
        // Translators: [option, physical] Preferences › General › Notification Position. The window's bottom-left corner, also in right-to-left languages. Max 30 chars.
        ToastPosition::BottomLeft => gettext("Bottom Left"),
        // Translators: [option] Preferences › General › Notification Position. Centred along the window's bottom edge. Max 30 chars.
        ToastPosition::BottomCenter => gettext("Bottom Center"),
        // Translators: [option, physical] Preferences › General › Notification Position. The window's bottom-right corner, also in right-to-left languages. Max 30 chars.
        ToastPosition::BottomRight => gettext("Bottom Right"),
    }
}

/// The "Notification Destination" combo's label for `routing`.
fn routing_label(routing: tililix_core::notify::Routing) -> String {
    use tililix_core::notify::Routing;
    match routing {
        // Translators: [option] Preferences › General › Notification Destination. Tililix decides per notification. Max 30 chars.
        Routing::Automatic => gettext("Automatic"),
        // Translators: [option] Preferences › General › Notification Destination. Prefer showing notifications inside Tililix. Max 30 chars.
        Routing::PreferInWindow => gettext("Tililix First"),
        // Translators: [option] Preferences › General › Notification Destination. Only desktop notifications. Max 30 chars.
        Routing::SystemOnly => gettext("Desktop Only"),
    }
}

/// The "Notification Destination" subtitle explaining `routing`; the row shows the
/// selected option's.
fn routing_subtitle(routing: tililix_core::notify::Routing) -> String {
    use tililix_core::notify::Routing;
    match routing {
        Routing::Automatic => gettext(
            // Translators: [row-subtitle] Preferences › General › Notification Destination. Explains “Automatic”.
            "In Tililix for hidden tabs, on the desktop when Tililix isn't the active window",
        ),
        Routing::PreferInWindow => gettext(
            // Translators: [row-subtitle] Preferences › General › Notification Destination. Explains “Tililix First”.
            "In whichever Tililix window is active; on the desktop only when none is",
        ),
        Routing::SystemOnly => gettext(
            // Translators: [row-subtitle] Preferences › General › Notification Destination. Explains “Desktop Only”.
            "On the desktop whenever a notification service runs; in Tililix otherwise",
        ),
    }
}

/// The name of `accent` on its Accent Colour chip (tooltip and accessible label).
pub(crate) fn accent_label(accent: tililix_core::notify::AccentColor) -> String {
    use tililix_core::notify::AccentColor;
    match accent {
        // Translators: [option] Preferences › General › Accent Colour. Follow the colour scheme's accent. Max 30 chars.
        AccentColor::Auto => pgettext("accent-colour", "Theme (auto)"),
        // Translators: [option] Preferences › General › Accent Colour. The colour scheme's red. Max 30 chars.
        AccentColor::Red => pgettext("accent-colour", "Red"),
        // Translators: [option] Preferences › General › Accent Colour. The colour scheme's green. Max 30 chars.
        AccentColor::Green => pgettext("accent-colour", "Green"),
        // Translators: [option] Preferences › General › Accent Colour. The colour scheme's yellow. Max 30 chars.
        AccentColor::Yellow => pgettext("accent-colour", "Yellow"),
        // Translators: [option] Preferences › General › Accent Colour. The colour scheme's blue. Max 30 chars.
        AccentColor::Blue => pgettext("accent-colour", "Blue"),
        // Translators: [option] Preferences › General › Accent Colour. The colour scheme's magenta. Max 30 chars.
        AccentColor::Magenta => pgettext("accent-colour", "Magenta"),
        // Translators: [option] Preferences › General › Accent Colour. The colour scheme's cyan. Max 30 chars.
        AccentColor::Cyan => pgettext("accent-colour", "Cyan"),
        // Translators: [option] Preferences › General › Accent Colour. The colour scheme's bright red. Max 30 chars.
        AccentColor::BrightRed => pgettext("accent-colour", "Bright Red"),
        // Translators: [option] Preferences › General › Accent Colour. The colour scheme's bright green. Max 30 chars.
        AccentColor::BrightGreen => pgettext("accent-colour", "Bright Green"),
        // Translators: [option] Preferences › General › Accent Colour. The colour scheme's bright yellow. Max 30 chars.
        AccentColor::BrightYellow => pgettext("accent-colour", "Bright Yellow"),
        // Translators: [option] Preferences › General › Accent Colour. The colour scheme's bright blue. Max 30 chars.
        AccentColor::BrightBlue => pgettext("accent-colour", "Bright Blue"),
        // Translators: [option] Preferences › General › Accent Colour. The colour scheme's bright magenta. Max 30 chars.
        AccentColor::BrightMagenta => pgettext("accent-colour", "Bright Magenta"),
        // Translators: [option] Preferences › General › Accent Colour. The colour scheme's bright cyan. Max 30 chars.
        AccentColor::BrightCyan => pgettext("accent-colour", "Bright Cyan"),
        // Translators: [option] Preferences › General › Accent Colour. The desktop's accent colour. Max 30 chars.
        AccentColor::System => pgettext("accent-colour", "System"),
    }
}

/// The clipboard policy combos' label for `policy`.
fn clipboard_policy_label(policy: tililix_core::clipboard::ClipboardPolicy) -> String {
    use tililix_core::clipboard::ClipboardPolicy;
    match policy {
        // Translators: [option] Preferences › General › Clipboard. Programs may do it without asking. Max 20 chars.
        ClipboardPolicy::Allow => gettext("Allow"),
        // Translators: [option] Preferences › General › Clipboard. A dialog asks each time. Max 20 chars.
        ClipboardPolicy::Ask => gettext("Ask"),
        // Translators: [option] Preferences › General › Clipboard. Always refused. Max 20 chars.
        ClipboardPolicy::Deny => gettext("Deny"),
    }
}

/// A combo model holding `labels` in order.
fn string_list(labels: impl IntoIterator<Item = String>) -> gtk4::StringList {
    let labels: Vec<String> = labels.into_iter().collect();
    gtk4::StringList::new(&labels.iter().map(String::as_str).collect::<Vec<_>>())
}

/// Where `value` sits in `all`, as a combo index (0 when absent).
fn combo_index<T: PartialEq>(all: &[T], value: &T) -> u32 {
    all.iter().position(|v| v == value).map_or(0, |i| i as u32)
}

/// Applies `settings` to the live config (saved after the usual debounce)
/// and to the draft.
fn store_global_notifications(
    app: &crate::application::Application,
    draft: &DraftState,
    settings: tililix_core::notify::GlobalNotificationSettings,
) {
    let mut config = app.config();
    config.notifications = settings;
    app.apply_and_persist_config(config);
    draft.config.borrow_mut().notifications = settings;
}

/// The General page's "Notifications" group. Like the rest of the page, it
/// applies and saves at once, and keeps the draft in step so that a later
/// profile Apply does not revert it.
fn build_global_notifications_group(
    app: &crate::application::Application,
    draft: &Rc<DraftState>,
) -> adw::PreferencesGroup {
    use tililix_core::notify::{GlobalNotificationSettings, Routing, ToastPosition};
    let current = draft.config.borrow().notifications;
    let group = adw::PreferencesGroup::builder()
        // Translators: [group-title] Preferences › Profile › Notifications group and General › Notifications group. Notifications that programs send. Max 40 chars.
        .title(glib::markup_escape_text(&gettext("Notifications")).as_str())
        .description(
            // Translators: [group-description] Preferences › General › Notifications. These settings apply to every profile. Max 80 chars.
            glib::markup_escape_text(&gettext("Program notifications from every profile."))
                .as_str(),
        )
        .build();

    let position_row = adw::ComboRow::builder()
        // Translators: [row-title] Preferences › General › Notifications. Picks where in-window notifications show. Max 30 chars.
        .title(gettext("Notification Position"))
        .subtitle(gettext(
            // Translators: [row-subtitle] Preferences › General › Notification Position. Explains the row.
            "Where notifications appear inside a Tililix window",
        ))
        .use_markup(false)
        .model(&string_list(
            ToastPosition::ALL.into_iter().map(toast_position_label),
        ))
        .selected(combo_index(&ToastPosition::ALL, &current.toast_position))
        .build();
    let routing_index = combo_index(&Routing::ALL, &current.routing);
    let routing_row = adw::ComboRow::builder()
        // Translators: [row-title] Preferences › General › Notifications. Picks whether notifications show in Tililix or on the desktop. Max 30 chars.
        .title(gettext("Notification Destination"))
        .subtitle(routing_subtitle(Routing::ALL[routing_index as usize]))
        .use_markup(false)
        .model(&string_list(Routing::ALL.into_iter().map(routing_label)))
        .selected(routing_index)
        .build();
    let accent = {
        let (app, draft) = (app.downgrade(), Rc::clone(draft));
        let scheme_app = app.clone();
        AccentChips::new(
            current.accent_color,
            Rc::new(move || scheme_app.upgrade().and_then(|app| shown_scheme(&app))),
            move |accent_color| {
                let Some(app) = app.upgrade() else {
                    return;
                };
                let settings = GlobalNotificationSettings {
                    accent_color,
                    ..app.notifications_global()
                };
                store_global_notifications(&app, &draft, settings);
            },
        )
    };

    {
        let (app, draft) = (app.downgrade(), Rc::clone(draft));
        position_row.connect_selected_notify(move |row| {
            let (Some(app), Some(&toast_position)) = (
                app.upgrade(),
                ToastPosition::ALL.get(row.selected() as usize),
            ) else {
                return;
            };
            let settings = GlobalNotificationSettings {
                toast_position,
                ..app.notifications_global()
            };
            store_global_notifications(&app, &draft, settings);
        });
    }
    {
        let (app, draft) = (app.downgrade(), Rc::clone(draft));
        routing_row.connect_selected_notify(move |row| {
            let index = row.selected() as usize;
            let (Some(app), Some(&routing)) = (app.upgrade(), Routing::ALL.get(index)) else {
                return;
            };
            row.set_subtitle(&routing_subtitle(routing));
            let settings = GlobalNotificationSettings {
                routing,
                ..app.notifications_global()
            };
            store_global_notifications(&app, &draft, settings);
        });
    }

    group.add(&position_row);
    group.add(&routing_row);
    group.add(accent.row());
    *draft.accent.borrow_mut() = Some(accent);
    group
}

/// The scheme an Auto accent reads in Preferences: the active window's (its focused pane's,
/// as the window chrome uses), else the default profile's.
fn shown_scheme(app: &crate::application::Application) -> Option<tililix_core::ColorScheme> {
    let window = app
        .active_window()
        .and_downcast::<crate::window::Window>()
        .or_else(|| app.known_windows().into_iter().next());
    if let Some(scheme) = window.and_then(|w| w.chrome_scheme()) {
        return Some(scheme);
    }
    let config = app.config();
    let (profile, _) =
        tililix_core::resolve_profile(None, &config.default_profile, &config.profiles);
    let themes = app.themes();
    Some(
        tililix_core::resolve_color_scheme(&profile.color_scheme, &themes)
            .0
            .clone(),
    )
}

/// CSS class of an accent chip.
pub(crate) const ACCENT_CHIP_CLASS: &str = "tililix-accent-chip";

/// The chips' look: compact, unfilled until ticked, and a ticked one ringed so the choice
/// shows on a colour dot as on a pill.
const ACCENT_CSS: &str = "\
button.tililix-accent-chip { padding: 2px 6px; min-width: 16px; min-height: 16px; \
background: none; box-shadow: none; } \
button.tililix-accent-chip.circular { padding: 2px; } \
button.tililix-accent-chip:hover { background: alpha(currentColor, 0.08); } \
button.tililix-accent-chip:checked { background: alpha(currentColor, 0.12); \
box-shadow: inset 0 0 0 2px alpha(currentColor, 0.7); }";

/// Loads [`ACCENT_CSS`] on the default display, once per process.
fn install_accent_css() {
    thread_local! {
        static INSTALLED: Cell<bool> = const { Cell::new(false) };
    }
    if INSTALLED.with(|installed| installed.replace(true)) {
        return;
    }
    let Some(display) = gdk4::Display::default() else {
        return;
    };
    let provider = gtk4::CssProvider::new();
    provider.load_from_string(ACCENT_CSS);
    gtk4::style_context_add_provider_for_display(
        &display,
        &provider,
        gtk4::STYLE_PROVIDER_PRIORITY_APPLICATION,
    );
}

/// The Accent Colour row, shared by Preferences and the first-run setup: one chip per
/// [`AccentColor`] in its order, each showing the colour it gives in the scheme `scheme`
/// returns (Auto and System with their name and a pin of that colour), the current one
/// ticked. `on_change` gets each new choice; [`Self::redraw`] repaints the colours after the
/// scheme changed.
pub(crate) struct AccentChips {
    row: adw::PreferencesRow,
    dots: Vec<gtk4::DrawingArea>,
}

impl AccentChips {
    /// The row with `current` ticked.
    pub(crate) fn new(
        current: tililix_core::notify::AccentColor,
        scheme: Rc<dyn Fn() -> Option<tililix_core::ColorScheme>>,
        on_change: impl Fn(tililix_core::notify::AccentColor) + 'static,
    ) -> Self {
        use tililix_core::notify::AccentColor;
        // Translators: [row-title] Preferences › General › Notifications, and first-run setup. Picks the colour of marks and highlights. Max 30 chars.
        let title = gettext("Accent Colour");
        let column = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .spacing(4)
            .margin_top(6)
            .margin_bottom(6)
            .margin_start(12)
            .margin_end(12)
            .build();
        column.append(
            &gtk4::Label::builder()
                .label(title.as_str())
                .use_markup(false)
                .xalign(0.0)
                .build(),
        );
        let subtitle = gtk4::Label::builder()
            // Translators: [row-subtitle] Preferences › General › Accent Colour, and first-run setup. What the accent colour paints: notification marks, progress, selected text and buttons. Max 60 chars.
            .label(gettext("Marks, progress, selection and buttons."))
            .use_markup(false)
            .wrap(true)
            .xalign(0.0)
            .build();
        subtitle.add_css_class("dim-label");
        subtitle.add_css_class("caption");
        column.append(&subtitle);
        install_accent_css();
        // One fixed line: Auto, the twelve colours spread evenly between, then System.
        // Its own top margin: the column's spacing suits title and description, but the
        // chips read as glued to the description without more room.
        let line = gtk4::Box::builder().spacing(4).margin_top(8).build();
        let colour_line = gtk4::Box::builder().homogeneous(true).hexpand(true).build();
        let mut system_chip = None;
        let on_change = Rc::new(on_change);
        let mut dots = Vec::new();
        let mut leader: Option<gtk4::ToggleButton> = None;
        for accent in AccentColor::ALL {
            let named = matches!(accent, AccentColor::Auto | AccentColor::System);
            let size = if named { 8 } else { 12 };
            let dot = gtk4::DrawingArea::builder()
                .content_width(size)
                .content_height(size)
                .valign(gtk4::Align::Center)
                .build();
            let scheme = Rc::clone(&scheme);
            dot.set_draw_func(move |_, cr, width, height| {
                let Some(rgb) = accent_rgb(accent, scheme().as_ref()) else {
                    return;
                };
                cr.set_source_rgb(
                    f64::from(rgb.0) / 255.0,
                    f64::from(rgb.1) / 255.0,
                    f64::from(rgb.2) / 255.0,
                );
                let (w, h) = (f64::from(width), f64::from(height));
                cr.arc(w / 2.0, h / 2.0, w.min(h) / 2.0, 0.0, std::f64::consts::TAU);
                let _ = cr.fill();
            });
            let name = accent_label(accent);
            let chip = gtk4::ToggleButton::builder()
                .tooltip_text(name.as_str())
                .active(accent == current)
                .build();
            // A colour chip shows only a dot: without a label it has no name to read out.
            chip.update_property(&[gtk4::accessible::Property::Label(&name)]);
            chip.add_css_class(ACCENT_CHIP_CLASS);
            chip.add_css_class(if named { "pill" } else { "circular" });
            if named {
                let content = gtk4::Box::builder().spacing(4).build();
                let name = if accent == AccentColor::Auto {
                    // Translators: [option] Preferences › General › Accent Colour chips, and First-run setup › Look step. Short name on the chip that follows the colour scheme's accent. Max 10 chars.
                    pgettext("accent-colour", "Auto")
                } else {
                    // Translators: [option] Preferences › General › Accent Colour chips, and First-run setup › Look step. Short name on the chip that uses the desktop's accent colour. Max 10 chars.
                    pgettext("accent-colour", "System")
                };
                let label = gtk4::Label::new(Some(&name));
                label.add_css_class("caption");
                content.append(&label);
                content.append(&dot);
                chip.set_child(Some(&content));
            } else {
                chip.set_child(Some(&dot));
            }
            chip.set_group(leader.as_ref());
            if leader.is_none() {
                leader = Some(chip.clone());
            }
            let on_change = Rc::clone(&on_change);
            chip.connect_toggled(move |chip| {
                if chip.is_active() {
                    on_change(accent);
                }
            });
            match accent {
                AccentColor::Auto => line.append(&chip),
                AccentColor::System => system_chip = Some(chip),
                _ => {
                    chip.set_halign(gtk4::Align::Center);
                    colour_line.append(&chip);
                }
            }
            dots.push(dot);
        }
        line.append(&colour_line);
        if let Some(system) = system_chip {
            line.append(&system);
        }
        column.append(&line);
        let row = adw::PreferencesRow::builder()
            .title(title.as_str())
            .use_markup(false)
            .activatable(false)
            .child(&column)
            .build();
        Self { row, dots }
    }

    /// The row to add to a boxed list.
    pub(crate) fn row(&self) -> &adw::PreferencesRow {
        &self.row
    }

    /// Repaints every chip's colour, after the scheme the chips read changed.
    pub(crate) fn redraw(&self) {
        for dot in &self.dots {
            dot.queue_draw();
        }
    }
}

/// The colour `accent` gives in `scheme`; System's is the desktop's accent. `None` without a
/// scheme for a scheme-derived accent.
fn accent_rgb(
    accent: tililix_core::notify::AccentColor,
    scheme: Option<&tililix_core::ColorScheme>,
) -> Option<(u8, u8, u8)> {
    if accent == tililix_core::notify::AccentColor::System {
        let rgba = adw::StyleManager::default().accent_color_rgba();
        let byte = |c: f32| (c.clamp(0.0, 1.0) * 255.0).round() as u8;
        return Some((byte(rgba.red()), byte(rgba.green()), byte(rgba.blue())));
    }
    accent.scheme_accent(scheme?).map(|a| a.fill)
}

/// The Background Opacity row, shared by Preferences and the first-run setup: a whole-percent
/// slider ([`percent_scale::whole_percent_scale`]) as its suffix, ticked at the default. The
/// caller connects the slider ([`percent_scale::connect_user_change`]), returned too.
pub(crate) fn background_opacity_row(opacity: f64) -> (adw::ActionRow, gtk4::Scale) {
    let row = adw::ActionRow::builder()
        // Translators: [row-title] Preferences › General › Window, and first-run setup. A slider for the window background's opacity. Max 30 chars.
        .title(gettext("Background Opacity"))
        // Translators: [row-subtitle] Preferences › General › Background Opacity, and first-run setup. Explains the slider.
        .subtitle(gettext("How transparent the window is."))
        .use_markup(false)
        .build();
    let scale = percent_scale::whole_percent_scale(
        opacity,
        tililix_core::AppearanceConfig::default().background_opacity,
        240,
    );
    row.add_suffix(&scale);
    (row, scale)
}

/// The bell's Flash Header switch, shared by Preferences and the first-run setup.
pub(crate) fn bell_flash_row(active: bool) -> adw::SwitchRow {
    adw::SwitchRow::builder()
        // Translators: [row-title] Preferences › Profile › Bell, and first-run setup. A switch that flashes the pane's header on a bell. Max 30 chars.
        .title(gettext("Flash Header"))
        // Translators: [row-subtitle] Preferences › Profile › Flash Header, and first-run setup. "It" is the pane; keep the typographic apostrophe of your language.
        .subtitle(gettext("Briefly flash the pane’s header when it rings."))
        .use_markup(false)
        .active(active)
        .build()
}

/// The General page's "Clipboard" group: what programs may do with the
/// clipboard (OSC 52). Like the rest of the page, it applies and saves at
/// once, and keeps the draft in step.
fn build_clipboard_group(
    app: &crate::application::Application,
    draft: &Rc<DraftState>,
) -> adw::PreferencesGroup {
    use tililix_core::clipboard::{ClipboardConfig, ClipboardPolicy};
    let current = draft.config.borrow().clipboard;
    let group = adw::PreferencesGroup::builder()
        // Translators: [group-title] Preferences › General › Clipboard group. What programs may do with the clipboard. Max 40 chars.
        .title(glib::markup_escape_text(&gettext("Clipboard")).as_str())
        // Translators: [group-description] Preferences › General › Clipboard. Keep “Neovim” and “SSH” as written: product and protocol names.
        .description(glib::markup_escape_text(&gettext("Requests from programs, such as copying from Neovim over SSH. Only the pane in use can make them.")).as_str())
        .build();
    /// Picks one direction out of the clipboard config.
    type Field = fn(&mut ClipboardConfig) -> &mut ClipboardPolicy;
    let rows: [(String, ClipboardPolicy, Field); 2] = [
        (
            // Translators: [row-title] Preferences › General › Clipboard. Whether programs (e.g. over SSH) may set the clipboard.
            gettext("Programs can write to the clipboard"),
            current.write,
            |c| &mut c.write,
        ),
        (
            // Translators: [row-title] Preferences › General › Clipboard. Whether programs may read the clipboard.
            gettext("Programs can read the clipboard"),
            current.read,
            |c| &mut c.read,
        ),
    ];
    for (title, policy, field) in rows {
        let row = adw::ComboRow::builder()
            .title(title.as_str())
            .use_markup(false)
            .model(&string_list(
                ClipboardPolicy::ALL.into_iter().map(clipboard_policy_label),
            ))
            .selected(combo_index(&ClipboardPolicy::ALL, &policy))
            .build();
        let (app, draft) = (app.downgrade(), Rc::clone(draft));
        row.connect_selected_notify(move |row| {
            let (Some(app), Some(&policy)) = (
                app.upgrade(),
                ClipboardPolicy::ALL.get(row.selected() as usize),
            ) else {
                return;
            };
            let mut config = app.config();
            *field(&mut config.clipboard) = policy;
            app.apply_and_persist_config(config);
            *field(&mut draft.config.borrow_mut().clipboard) = policy;
        });
        group.add(&row);
    }
    group
}

/// The first General group: the system's default terminal, one row that acts at once. The
/// group is hidden with its row (unsupported desktop, or the state not read yet).
fn build_default_terminal_group(
    env: Rc<crate::default_terminal::Env>,
    toast: Rc<dyn Fn(adw::Toast)>,
) -> adw::PreferencesGroup {
    let group = adw::PreferencesGroup::builder()
        // Translators: [group-title] Preferences › General › Default Terminal group. The terminal other programs open. Max 40 chars.
        .title(glib::markup_escape_text(&gettext("Default Terminal")).as_str())
        .visible(false)
        .build();
    let row = crate::default_terminal::row(env, toast);
    row.bind_property("visible", &group, "visible")
        .sync_create()
        .build();
    group.add(&row);
    group
}

/// Builds the General page with window-level settings.
///
/// General settings are instant-apply. The draft is kept in sync so that a
/// later profile Apply doesn't revert them.
fn build_general_page(
    app: &crate::application::Application,
    draft: &Rc<DraftState>,
    toast: Rc<dyn Fn(adw::Toast)>,
) -> adw::PreferencesPage {
    let config = draft.config.borrow().clone();

    let page = adw::PreferencesPage::builder()
        // Translators: [label] Preferences › Page switcher. The page with settings shared by every profile. Max 20 chars.
        .title(pgettext("preferences-page", "General"))
        .icon_name("preferences-system-symbolic")
        .build();

    // --- Window group ---
    let window_group = adw::PreferencesGroup::builder()
        // Translators: [group-title] Preferences › General › Window group. Settings of the whole window. Max 40 chars.
        .title(glib::markup_escape_text(&gettext("Window")).as_str())
        .build();

    let (opacity_row, scale) = background_opacity_row(config.appearance.background_opacity);

    // Blur only acts on a translucent window, so it greys out at full opacity.
    let blur_row = adw::SwitchRow::builder()
        // Translators: [row-title] Preferences › General › Window. A switch that blurs what shows through a translucent window. Max 30 chars.
        .title(gettext("Blur Background"))
        .subtitle(gettext(
            // Translators: [row-subtitle] Preferences › General › Window › Blur Background. Only some compositors (the desktop's window manager) can blur. Max 80 chars.
            "Blur what shows through the window, where the compositor supports it.",
        ))
        .use_markup(false)
        .active(config.appearance.background_blur)
        .sensitive(config.appearance.background_opacity < 1.0)
        .build();

    {
        let app_weak = app.downgrade();
        let draft_sync = Rc::clone(draft);
        let blur_row = blur_row.downgrade();
        let live = FrameCoalescer::attach(&scale, move |value| {
            let Some(app) = app_weak.upgrade() else {
                return;
            };
            let mut config = app.config();
            config.appearance.background_opacity = value;
            app.apply_and_persist_config(config);
        });
        connect_user_change(&scale, move |scale, value| {
            draft_sync.config.borrow_mut().appearance.background_opacity = value;
            if let Some(row) = blur_row.upgrade() {
                row.set_sensitive(value < 1.0);
            }
            live.push(scale, value);
        });
    }
    {
        let app_weak = app.downgrade();
        let draft_sync = Rc::clone(draft);
        blur_row.connect_active_notify(move |row| {
            let Some(app) = app_weak.upgrade() else {
                return;
            };
            let mut config = app.config();
            config.appearance.background_blur = row.is_active();
            app.apply_and_persist_config(config);
            draft_sync.config.borrow_mut().appearance.background_blur = row.is_active();
        });
    }

    window_group.add(&opacity_row);
    window_group.add(&blur_row);
    page.add(&build_default_terminal_group(
        Rc::new(crate::default_terminal::Env::from_process()),
        toast,
    ));
    page.add(&window_group);

    // --- Unfocused Panes group ---
    let unfocused_group = adw::PreferencesGroup::builder()
        // Translators: [group-title] Preferences › General › Unfocused Panes group. Panes without the keyboard focus. Max 40 chars.
        .title(glib::markup_escape_text(&gettext("Unfocused Panes")).as_str())
        .description(
            glib::markup_escape_text(&gettext(
                // Translators: [group-description] Preferences › General › Unfocused Panes. Explains the group. Max 80 chars.
                "How inactive panes appear when another pane is focused.",
            ))
            .as_str(),
        )
        .build();

    let text_transparency_row = adw::ActionRow::builder()
        // Translators: [row-title] Preferences › General › Unfocused Panes. A slider that fades the text of unfocused panes. Max 30 chars.
        .title(gettext("Text Transparency"))
        // Translators: [row-subtitle] Preferences › General › Text Transparency. Explains the slider.
        .subtitle(gettext("How transparent text is in unfocused panes."))
        .use_markup(false)
        .build();

    let defaults = tililix_core::AppearanceConfig::default();
    let opacity_scale = whole_percent_scale(
        config.appearance.unfocused_text_transparency,
        defaults.unfocused_text_transparency,
        240,
    );

    {
        let app_weak = app.downgrade();
        let draft_sync = Rc::clone(draft);
        let live = FrameCoalescer::attach(&opacity_scale, move |value| {
            let Some(app) = app_weak.upgrade() else {
                return;
            };
            let mut config = app.config();
            config.appearance.unfocused_text_transparency = value;
            app.apply_and_persist_config(config);
        });
        connect_user_change(&opacity_scale, move |scale, value| {
            draft_sync
                .config
                .borrow_mut()
                .appearance
                .unfocused_text_transparency = value;
            live.push(scale, value);
        });
    }

    text_transparency_row.add_suffix(&opacity_scale);
    unfocused_group.add(&text_transparency_row);

    let desat_row = adw::ActionRow::builder()
        // Translators: [row-title] Preferences › General › Unfocused Panes. A slider that greys out unfocused panes. Max 30 chars.
        .title(gettext("Text Desaturation"))
        // Translators: [row-subtitle] Preferences › General › Text Desaturation. Explains the slider.
        .subtitle(gettext("How much color to remove from unfocused panes."))
        .use_markup(false)
        .build();

    let desat_scale = whole_percent_scale(
        config.appearance.unfocused_text_desaturation,
        defaults.unfocused_text_desaturation,
        240,
    );

    {
        let app_weak = app.downgrade();
        let draft_sync = Rc::clone(draft);
        let live = FrameCoalescer::attach(&desat_scale, move |value| {
            let Some(app) = app_weak.upgrade() else {
                return;
            };
            let mut config = app.config();
            config.appearance.unfocused_text_desaturation = value;
            app.apply_and_persist_config(config);
        });
        connect_user_change(&desat_scale, move |scale, value| {
            draft_sync
                .config
                .borrow_mut()
                .appearance
                .unfocused_text_desaturation = value;
            live.push(scale, value);
        });
    }

    desat_row.add_suffix(&desat_scale);
    unfocused_group.add(&desat_row);
    page.add(&unfocused_group);

    // --- Context Indicators group ---
    let context_group = adw::PreferencesGroup::builder()
        // Translators: [group-title] Preferences › General › Context Indicators group. Marks showing which tab colour a pane has. Max 40 chars.
        .title(glib::markup_escape_text(&gettext("Context Indicators")).as_str())
        // Translators: [group-description] Preferences › General › Context Indicators. Explains the group. Max 80 chars.
        .description(glib::markup_escape_text(&gettext("Visual cues for tab identity.")).as_str())
        .build();

    // Fix #7: add subtitle.
    let border_row = adw::SwitchRow::builder()
        // Translators: [row-title] Preferences › General › Context Indicators. A switch for a coloured border inside panes. Max 30 chars.
        .title(gettext("Inner Border"))
        // Translators: [row-subtitle] Preferences › General › Inner Border. Explains the switch.
        .subtitle(gettext("Colored line around panes with a tab color."))
        .use_markup(false)
        .active(config.appearance.context_border)
        .build();

    {
        let app_weak = app.downgrade();
        let draft_sync = Rc::clone(draft);
        border_row.connect_active_notify(move |row| {
            let Some(app) = app_weak.upgrade() else {
                return;
            };
            let mut config = app.config();
            config.appearance.context_border = row.is_active();
            app.apply_and_persist_config(config);
            draft_sync.config.borrow_mut().appearance.context_border = row.is_active();
        });
    }

    context_group.add(&border_row);
    page.add(&context_group);
    page.add(&build_pane_feedback_group(app, draft));
    page.add(&build_global_notifications_group(app, draft));
    page.add(&build_clipboard_group(app, draft));
    page.add(&build_behavior_group(app, draft));
    page.add(&build_files_group());

    page
}

/// Most file labels the Restore question names; the rest shows as "…".
const RESTORE_NAMES_SHOWN: usize = 5;

/// `count` as a plural-form argument; a count past `u32::MAX` reads as `u32::MAX`.
fn plural_count(count: usize) -> u32 {
    count.try_into().unwrap_or(u32::MAX)
}

/// "1 theme", "3 themes", in the session language.
fn theme_count(count: usize) -> String {
    let n = plural_count(count);
    ngettext_f(
        // Translators: [dialog-body] Preferences › General › Restore Default Themes and Shaders dialog. Part of the sentence “Adds 2 themes and 1 shader: …”. {n}: how many themes, e.g. `2`.
        "{n} theme",
        "{n} themes",
        n,
        &[("n", &n)],
    )
}

/// "1 shader", "3 shaders", in the session language.
fn shader_count(count: usize) -> String {
    let n = plural_count(count);
    ngettext_f(
        // Translators: [dialog-body] Preferences › General › Restore Default Themes and Shaders dialog. Part of the sentence “Adds 2 themes and 1 shader: …”; a shader is an animated effect file. {n}: how many shaders, e.g. `1`.
        "{n} shader",
        "{n} shaders",
        n,
        &[("n", &n)],
    )
}

/// The Restore question's body: a count per kind, then up to [`RESTORE_NAMES_SHOWN`] labels
/// in plan order, in the session language. Labels are copied as plain text.
fn restore_summary(plan: &crate::shipped_files::RestorePlan) -> String {
    use tililix_core::shipped::ShippedKind;
    let count = |kind| plan.adds.iter().filter(|add| add.kind == kind).count();
    let items = match (count(ShippedKind::Theme), count(ShippedKind::Shader)) {
        (themes, 0) => theme_count(themes),
        (0, shaders) => shader_count(shaders),
        (themes, shaders) => gettext_f(
            // Translators: [dialog-body] Preferences › General › Restore Default Themes and Shaders dialog. Part of the sentence “Adds 2 themes and 1 shader: …”. {themes}: a count of themes, e.g. `2 themes`. {shaders}: a count of shaders, e.g. `1 shader`.
            "{themes} and {shaders}",
            &[
                ("themes", &theme_count(themes)),
                ("shaders", &shader_count(shaders)),
            ],
        ),
    };
    let mut names = plan
        .adds
        .iter()
        .take(RESTORE_NAMES_SHOWN)
        .map(|add| add.label.as_str())
        .collect::<Vec<_>>()
        .join(", ");
    if plan.adds.len() > RESTORE_NAMES_SHOWN {
        names.push_str(", …");
    }
    gettext_f(
        // Translators: [dialog-body] Preferences › General › Restore Default Themes and Shaders dialog. Says which default files the restore would add. {items}: the counts, e.g. `2 themes and 1 shader`. {names}: up to five file names, comma-separated, e.g. `Dracula (new), Nord, crt`.
        "Adds {items}: {names}",
        &[("items", &items), ("names", &names)],
    )
}

/// The toast after Restore: how many files it wrote (a planned file that changed meanwhile is
/// left alone and not counted), how many failed and the first reason, or both. When every
/// planned file changed meanwhile it says there was nothing to restore, not "all in place":
/// a file the user created meanwhile is not the default. In the session language, but the
/// reason is the system's error, in English.
fn restore_result(written: usize, errors: &[std::io::Error]) -> String {
    let restored = |n: u32| {
        ngettext_f(
            // Translators: [toast] Preferences › General › Restore Default Themes and Shaders › Result. Also the first half of “Restored 3 files, 1 could not be restored: …”. {n}: how many files were written, e.g. `3`. Max 40 chars.
            "Restored {n} file",
            "Restored {n} files",
            n,
            &[("n", &n)],
        )
    };
    let (n, failed) = (plural_count(written), plural_count(errors.len()));
    match (written, errors.first()) {
        // Translators: [toast] Preferences › General › Restore Default Themes and Shaders › Result. Every missing default file appeared meanwhile. Max 40 chars.
        (0, None) => gettext("Nothing to restore"),
        (_, None) => restored(n),
        (0, Some(first)) => ngettext_f(
            // Translators: [toast] Preferences › General › Restore Default Themes and Shaders › Result. No file could be written. {n}: how many files failed, e.g. `2`. {reason}: the system's error for the first one, in English, e.g. `Permission denied (os error 13)`.
            "{n} file could not be restored: {reason}",
            "{n} files could not be restored: {reason}",
            failed,
            &[("n", &failed), ("reason", first)],
        ),
        (_, Some(first)) => gettext_f(
            // Translators: [toast] Preferences › General › Restore Default Themes and Shaders › Result. Some files were written and some failed. {restored}: what was written, e.g. `Restored 3 files`. {failed}: what failed, e.g. `1 could not be restored: Permission denied (os error 13)`.
            "{restored}, {failed}",
            &[
                ("restored", &restored(n)),
                (
                    "failed",
                    &ngettext_f(
                        // Translators: [toast] Preferences › General › Restore Default Themes and Shaders › Result. Second half of “Restored 3 files, 1 could not be restored: …”: “files” is understood from the first half. {n}: how many files failed, e.g. `1`. {reason}: the system's error for the first one, in English, e.g. `Permission denied (os error 13)`.
                        "{n} could not be restored: {reason}",
                        "{n} could not be restored: {reason}",
                        failed,
                        &[("n", &failed), ("reason", first)],
                    ),
                ),
            ],
        ),
    }
}

/// Opens a folder in the file manager; display tests record instead of starting `xdg-open`.
type FolderOpener = Rc<dyn Fn(&std::path::Path) -> Result<(), String>>;

/// The app's opener: `xdg-open` with the user's own `GDK_DEBUG`.
pub(crate) fn open_with_xdg(dir: &std::path::Path) -> Result<(), String> {
    crate::launcher_env::xdg_open(dir.as_os_str())
        .map(|_| ())
        .map_err(|error| error.to_string())
}

/// Creates `dir` when missing, then hands it to `open`. A relative `dir` is refused before
/// anything is created: it would land in the working directory and could read as an option.
pub(crate) fn open_files_folder(
    dir: &std::path::Path,
    open: &dyn Fn(&std::path::Path) -> Result<(), String>,
) -> Result<(), crate::shader_library::OpenFolderError> {
    use crate::shader_library::OpenFolderError;
    let dir = crate::shader_library::openable_folder(dir)?;
    crate::shader_library::ensure_dir(dir)
        .map_err(|error| OpenFolderError::Io(error.to_string()))?;
    open(dir).map_err(OpenFolderError::Io)
}

/// Shows `text` as a plain-text toast in the Preferences dialog holding `widget`; only logged
/// when `widget` has left it (the dialog closed meanwhile). Each answers a click, so it shows
/// at once (high priority) instead of waiting behind an earlier toast.
fn toast_in_dialog(widget: &impl IsA<gtk4::Widget>, text: &str) {
    match widget
        .ancestor(adw::ToastOverlay::static_type())
        .and_downcast::<adw::ToastOverlay>()
    {
        Some(overlay) => overlay.add_toast(
            adw::Toast::builder()
                .title(text)
                .use_markup(false)
                .priority(adw::ToastPriority::High)
                .build(),
        ),
        None => log::info!("{text}"),
    }
}

/// An activatable row with a leading icon; title and subtitle are plain text.
fn files_row(title: &str, subtitle: &str, icon: &str) -> adw::ActionRow {
    let row = adw::ActionRow::builder()
        .title(title)
        .subtitle(subtitle)
        .activatable(true)
        .use_markup(false)
        .build();
    row.add_prefix(&gtk4::Image::from_icon_name(icon));
    row
}

/// The "Themes and Shaders" group of the General page: open either folder (created when
/// missing) and restore the default files. Both folders follow `XDG_CONFIG_HOME` at each use,
/// like the config file.
fn build_files_group() -> adw::PreferencesGroup {
    build_files_group_with(Rc::new(open_with_xdg))
}

/// One open-folder row: title, subtitle (in the session language), and the folder, looked up
/// at each click.
type FolderRow = (String, String, fn() -> std::path::PathBuf);

/// [`build_files_group`] with the folder opener injected.
fn build_files_group_with(open: FolderOpener) -> adw::PreferencesGroup {
    let group = adw::PreferencesGroup::builder()
        // Translators: [group-title] Preferences › General › Themes and Shaders group. Opens the folders of colour themes and shaders, and restores the default ones. Max 40 chars.
        .title(glib::markup_escape_text(&gettext("Themes and Shaders")).as_str())
        .build();
    let folders: [FolderRow; 2] = [
        (
            // Translators: [row-title] Preferences › General › Themes and Shaders. Opens the folder of colour themes in the file manager. Max 40 chars.
            gettext("Open Themes Folder"),
            // Translators: [row-subtitle] Preferences › General › Themes and Shaders › Open Themes Folder. Keep .toml as written: a file extension. Max 60 chars.
            gettext("Color themes, one .toml file each."),
            crate::theme_folder::themes_dir,
        ),
        (
            // Translators: [row-title] Preferences › General › Themes and Shaders. Opens the folder of shaders (animated effects) in the file manager. Max 40 chars.
            gettext("Open Shaders Folder"),
            // Translators: [row-subtitle] Preferences › General › Themes and Shaders › Open Shaders Folder. Keep .glsl as written: a file extension. Max 60 chars.
            gettext("Shaders, one .glsl file each."),
            crate::shader_library::library_dir,
        ),
    ];
    for (title, subtitle, dir) in folders {
        let row = files_row(&title, &subtitle, "folder-open-symbolic");
        let open = Rc::clone(&open);
        row.connect_activated(move |row| {
            let dir = dir();
            if let Err(reason) = open_files_folder(&dir, &*open) {
                log::warn!("could not open {}: {reason}", dir.display());
                let reason = reason.message(Lang::Ui);
                toast_in_dialog(
                    row,
                    &pgettext_f(
                        "toast",
                        // Translators: [toast] Preferences › General › Themes and Shaders › Open Themes Folder and Open Shaders Folder. The folder could not be opened in the file manager. {reason}: why, from the system, e.g. `the shader library folder shaders is not an absolute path`. Max 80 chars.
                        "Could not open the folder: {reason}",
                        &[("reason", &reason)],
                    ),
                );
            }
        });
        group.add(&row);
    }
    let restore = files_row(
        // Translators: [row-title] Preferences › General › Themes and Shaders. Puts back the themes and shaders Tililix ships. Max 50 chars.
        &gettext("Restore Default Themes and Shaders"),
        &gettext(
            // Translators: [row-subtitle] Preferences › General › Themes and Shaders › Restore Default Themes and Shaders. A default file the user edited is kept, and the default is added next to it under another name. Max 100 chars.
            "Adds the ones that are missing. Edited files are kept; the default comes beside them.",
        ),
        "document-revert-symbolic",
    );
    restore.connect_activated(start_restore);
    group.add(&restore);
    group
}

/// The suffix of a side theme's title and of its label.
const NEW_SUFFIX: &str = "(new)";

/// Plans a restore on GIO's blocking pool, then asks, or says in a toast that there is nothing
/// to add. The row stays insensitive until the question is answered and the files written,
/// so a second click cannot start another.
fn start_restore(row: &adw::ActionRow) {
    row.set_sensitive(false);
    let config_dir = crate::config_watcher::config_dir();
    let row = row.clone();
    glib::spawn_future_local(async move {
        let dir = config_dir.clone();
        let planned =
            gio::spawn_blocking(move || crate::shipped_files::restore_plan(&dir, NEW_SUFFIX)).await;
        match planned {
            Ok(plan) if plan.adds.is_empty() => {
                row.set_sensitive(true);
                toast_in_dialog(
                    &row,
                    // Translators: [toast] Preferences › General › Themes and Shaders › Restore Default Themes and Shaders. Nothing is missing, so nothing is restored. Max 50 chars.
                    &gettext("Default themes and shaders are all in place"),
                );
            }
            Ok(plan) => confirm_restore(&row, plan, config_dir),
            Err(_) => {
                row.set_sensitive(true);
                log::warn!("planning the restore stopped unexpectedly");
            }
        }
    });
}

/// The Restore question over `row`; Restore writes `plan` on GIO's blocking pool and reports
/// in a toast. Any other answer (Cancel, Escape) writes nothing.
fn confirm_restore(
    row: &adw::ActionRow,
    plan: crate::shipped_files::RestorePlan,
    config_dir: std::path::PathBuf,
) {
    let dialog = adw::AlertDialog::new(
        // Translators: [dialog-heading] Preferences › General › Themes and Shaders › Restore question. Asks before adding the missing default files. Max 50 chars.
        Some(&gettext("Restore Default Themes and Shaders?")),
        Some(&restore_summary(&plan)),
    );
    // Translators: [dialog-response, mnemonic] Preferences › General › Themes and Shaders › Restore question. Closes the dialog and writes nothing; keep exactly one underscore before the access key. Max 20 chars.
    dialog.add_response("cancel", &gettext("_Cancel"));
    // Translators: [dialog-response, mnemonic] Preferences › General › Themes and Shaders › Restore question. Adds the missing default files; keep exactly one underscore before the access key. Max 20 chars.
    dialog.add_response("restore", &gettext("_Restore"));
    dialog.set_response_appearance("restore", adw::ResponseAppearance::Suggested);
    dialog.set_default_response(Some("restore"));
    dialog.set_close_response("cancel");
    let row = row.clone();
    dialog.choose(
        Some(&row.clone()),
        gio::Cancellable::NONE,
        move |response| {
            if response != "restore" {
                row.set_sensitive(true);
                return;
            }
            glib::spawn_future_local(async move {
                let written = gio::spawn_blocking(move || {
                    crate::shipped_files::restore(&config_dir, &plan, NEW_SUFFIX)
                })
                .await;
                row.set_sensitive(true);
                match written {
                    Ok(restored) => {
                        toast_in_dialog(&row, &restore_result(restored.written, &restored.errors))
                    }
                    Err(_) => log::warn!("the restore stopped unexpectedly"),
                }
            });
        },
    );
}

/// An open Preferences switch for a `[behavior]` key, and the key it shows.
pub(crate) type BehaviorRow = (
    glib::WeakRef<adw::SwitchRow>,
    fn(&mut tililix_core::BehaviorConfig) -> &mut bool,
);

/// The "Behavior" group: the `[behavior]` switches, which follow the config
/// while open.
fn build_behavior_group(
    app: &crate::application::Application,
    draft: &Rc<DraftState>,
) -> adw::PreferencesGroup {
    let group = adw::PreferencesGroup::builder()
        // Translators: [group-title] Preferences › General › Behavior group. Switches for questions asked before closing. Max 40 chars.
        .title(glib::markup_escape_text(&gettext("Behavior")).as_str())
        .build();
    let mut behavior = draft.config.borrow().behavior;
    /// Picks one switch out of the behavior config.
    type Field = fn(&mut tililix_core::BehaviorConfig) -> &mut bool;
    let rows: [(String, String, Field); 3] = [
        (
            // Translators: [row-title] Preferences › General › Behavior. A switch: ask before a close ends a running command. Max 50 chars.
            gettext("Confirm Closing Running Processes"),
            // Translators: [row-subtitle] Preferences › General › Behavior › Confirm Closing Running Processes. Explains the switch; a command is a program started from the shell. Max 100 chars.
            gettext("Ask before closing a pane, tab or window whose shell is running a command."),
            |b| &mut b.prompt_on_close_process,
        ),
        (
            // Translators: [row-title] Preferences › General › Behavior. A switch: ask before closing a window with several tabs. Max 50 chars.
            gettext("Confirm Closing Windows with Several Tabs"),
            // Translators: [row-subtitle] Preferences › General › Behavior › Confirm Closing Windows with Several Tabs. Explains the switch. Max 100 chars.
            gettext("Ask before closing a window that has two tabs or more open."),
            |b| &mut b.prompt_on_close_multiple_tabs,
        ),
        (
            // Translators: [row-title] Preferences › General › Behavior. A switch: Ctrl+Tab goes to the tab used before instead of the next one in the tab bar. Max 50 chars.
            gettext("Switch Tabs in Recently Used Order"),
            // Translators: [row-subtitle] Preferences › General › Behavior › Switch Tabs in Recently Used Order. Explains the switch; Ctrl+Tab, Ctrl+Page Up and Ctrl+Page Down are key combinations, keep the key names as they are written on keyboards. Max 100 chars.
            gettext("Ctrl+Tab goes back to the tab used before; Ctrl+Page Up and Page Down keep the tab bar order."),
            |b| &mut b.cycle_tabs_by_recent_use,
        ),
    ];
    for (title, subtitle, field) in rows {
        let row = adw::SwitchRow::builder()
            .title(title)
            .subtitle(subtitle)
            .use_markup(false)
            .active(*field(&mut behavior))
            .build();
        app.track_behavior_row(&row, field);
        let (app, draft) = (app.downgrade(), Rc::clone(draft));
        row.connect_active_notify(move |row| {
            let Some(app) = app.upgrade() else {
                return;
            };
            let mut config = app.config();
            *field(&mut config.behavior) = row.is_active();
            app.apply_and_persist_config(config);
            *field(&mut draft.config.borrow_mut().behavior) = row.is_active();
        });
        group.add(&row);
    }
    group
}

/// The "Pane Feedback" group: switches for the size hint and the copy pill.
fn build_pane_feedback_group(
    app: &crate::application::Application,
    draft: &Rc<DraftState>,
) -> adw::PreferencesGroup {
    let group = adw::PreferencesGroup::builder()
        // Translators: [group-title] Preferences › General › Pane Feedback group. Brief hints a pane shows. Max 40 chars.
        .title(glib::markup_escape_text(&gettext("Pane Feedback")).as_str())
        .build();
    let appearance = draft.config.borrow().appearance.clone();
    /// Picks one switch out of the appearance config.
    type Field = fn(&mut tililix_core::AppearanceConfig) -> &mut bool;
    let rows: [(String, String, bool, Field); 3] = [
        (
            // Translators: [row-title] Preferences › General › Pane Feedback. A switch for the size hint shown while resizing. Max 30 chars.
            gettext("Show Size While Resizing"),
            // Translators: [row-subtitle] Preferences › General › Show Size While Resizing. Explains the switch.
            gettext("Columns and rows briefly appear in the middle of a pane when its size or zoom changes."),
            appearance.size_hint,
            |a| &mut a.size_hint,
        ),
        (
            // Translators: [row-title] Preferences › General › Pane Feedback. A switch for the notification shown after a copy. Max 30 chars.
            gettext("Confirm Copies"),
            // Translators: [row-subtitle] Preferences › General › Confirm Copies. Keep the same words as the “Copied to clipboard” notification, in your language's quotes.
            gettext("A brief \u{201c}Copied to clipboard\u{201d} toast names the pane that copied."),
            appearance.copy_toast,
            |a| &mut a.copy_toast,
        ),
        (
            // Translators: [row-title] Preferences › General › Pane Feedback. A switch for showing a hovered link's address. Max 30 chars.
            gettext("Show Link Targets"),
            // Translators: [row-subtitle] Preferences › General › Show Link Targets. Explains the switch.
            gettext("Hovering a link shows where it leads."),
            appearance.link_target,
            |a| &mut a.link_target,
        ),
    ];
    for (title, subtitle, active, field) in rows {
        let row = adw::SwitchRow::builder()
            .title(title.as_str())
            .subtitle(subtitle.as_str())
            .use_markup(false)
            .active(active)
            .build();
        let app_weak = app.downgrade();
        let draft_sync = Rc::clone(draft);
        row.connect_active_notify(move |row| {
            let Some(app) = app_weak.upgrade() else {
                return;
            };
            let mut config = app.config();
            *field(&mut config.appearance) = row.is_active();
            app.apply_and_persist_config(config);
            *field(&mut draft_sync.config.borrow_mut().appearance) = row.is_active();
        });
        group.add(&row);
    }
    group
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A config with profiles `default` (the default), `work` and `home`.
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

    /// `default_scheme()` renamed to `slug`, shown as `display`.
    fn named_theme(slug: &str, display: &str) -> tililix_core::ColorScheme {
        tililix_core::ColorScheme {
            name: slug.into(),
            display_name: display.into(),
            ..tililix_core::color_scheme::default_scheme().clone()
        }
    }

    /// Entries are `(slug, display name)` in `listed` order, the built-in themes included.
    #[test]
    fn the_theme_picker_lists_display_names_in_order_with_the_built_ins() {
        let themes = tililix_core::ThemeLibrary::from_schemes([
            named_theme("zed", "Alpha"),
            named_theme("abc", "Zulu"),
        ]);
        let pair = |slug: &str, label: &str| (slug.to_string(), label.to_string());
        assert_eq!(
            scheme_choices(&themes),
            [
                pair("zed", "Alpha"),
                pair(tililix_core::DEFAULT_SCHEME, "Tililix"),
                pair(tililix_core::DEFAULT_LIGHT_SCHEME, "Tililix Light"),
                pair("abc", "Zulu")
            ]
        );
    }

    /// Adversary: a theme titled with Pango markup shows it literally in the combo.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh the_theme_picker_shows_display_names_as_plain_text"]
    fn the_theme_picker_shows_display_names_as_plain_text() {
        crate::test_display::init_test_display();
        libadwaita::init().expect("adw init");
        let home =
            std::env::temp_dir().join(format!("tililix-prefs-markup-{}", std::process::id()));
        std::fs::create_dir_all(&home).expect("scratch config home");
        std::env::set_var("XDG_CONFIG_HOME", &home);
        let shown = "<b>Bold</b> &amp; <span foreground='red'>x</span>";

        let app = crate::application::Application::default();
        let _ = app.seed_workspace();
        let mut config = three_profiles();
        config.profiles.get_mut("work").expect("work").color_scheme = "bold".into();
        app.set_config_for_test(config);
        app.set_themes_for_test(tililix_core::ThemeLibrary::from_schemes([named_theme(
            "bold", shown,
        )]));
        let window = crate::window::Window::new_empty(&app);
        window.present();
        let draft = DraftState::new(app.config());
        let dialog = open_preferences(&window, &draft, Some("work"));
        let page = find_nav(dialog.upcast_ref())
            .and_then(|nav| nav.visible_page())
            .expect("the editor page");

        let mut combo = None;
        let mut labels = Vec::new();
        let mut stack = vec![page.upcast::<gtk4::Widget>()];
        while let Some(widget) = stack.pop() {
            if let Some(row) = widget.downcast_ref::<adw::ComboRow>() {
                if row.title() == "Color Scheme" {
                    combo = Some(row.clone());
                }
            }
            let mut child = widget.first_child();
            while let Some(c) = child {
                child = c.next_sibling();
                stack.push(c);
            }
        }
        let combo = combo.expect("the theme combo");
        let model = combo
            .model()
            .and_downcast::<gtk4::StringList>()
            .expect("a string list");
        assert_eq!(model.string(combo.selected()).as_deref(), Some(shown));
        let mut stack = vec![combo.clone().upcast::<gtk4::Widget>()];
        while let Some(widget) = stack.pop() {
            if let Some(label) = widget.downcast_ref::<gtk4::Label>() {
                labels.push(label.clone());
            }
            let mut child = widget.first_child();
            while let Some(c) = child {
                child = c.next_sibling();
                stack.push(c);
            }
        }
        let label = labels
            .iter()
            .find(|l| l.label() == shown)
            .expect("the selected theme's label shows the raw title");
        assert!(!label.uses_markup(), "shown as plain text");

        dialog.force_close();
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn deleting_carries_only_the_deletion_to_the_live_config() {
        let mut live = three_profiles();
        let mut draft = live.clone();
        draft.profiles.get_mut("home").expect("home").font_size = 30.0;
        let mut renames = Vec::new();

        let deleted = delete_from_configs(&mut live, &mut draft, &mut renames, "work");

        assert_eq!(deleted, Ok(Some("work".to_string())));
        assert!(!live.profiles.contains_key("work"));
        assert!(!draft.profiles.contains_key("work"));
        assert_ne!(
            live.profiles["home"].font_size, 30.0,
            "staged edit not applied"
        );
        assert_eq!(draft.profiles["home"].font_size, 30.0, "staged edit kept");
    }

    #[test]
    fn deleting_a_renamed_profile_removes_its_saved_name() {
        let mut live = three_profiles();
        let mut draft = live.clone();
        draft
            .rename_profile_config("work", "night")
            .expect("free name");
        let mut renames = vec![("work".to_string(), "night".to_string())];

        let deleted = delete_from_configs(&mut live, &mut draft, &mut renames, "night");

        assert_eq!(deleted, Ok(Some("work".to_string())));
        assert!(!live.profiles.contains_key("work"));
        assert!(!draft.profiles.contains_key("night"));
        assert!(renames.is_empty(), "no rename left for a deleted profile");
    }

    #[test]
    fn the_default_profile_is_never_deleted() {
        let mut live = three_profiles();
        let mut draft = live.clone();
        let default = live.default_profile.clone();
        let (live_before, draft_before) = (live.clone(), draft.clone());

        let deleted = delete_from_configs(&mut live, &mut draft, &mut Vec::new(), &default);

        assert!(deleted.is_err());
        assert_eq!(live.profiles.len(), live_before.profiles.len());
        assert_eq!(draft.profiles.len(), draft_before.profiles.len());
    }

    #[test]
    fn deleting_a_profile_renamed_twice_removes_its_saved_name() {
        let mut live = three_profiles();
        let mut draft = live.clone();
        draft
            .rename_profile_config("work", "night")
            .expect("free name");
        draft
            .rename_profile_config("night", "day")
            .expect("free name");
        let mut renames = vec![
            ("work".to_string(), "night".to_string()),
            ("night".to_string(), "day".to_string()),
        ];

        let deleted = delete_from_configs(&mut live, &mut draft, &mut renames, "day");

        assert_eq!(deleted, Ok(Some("work".to_string())));
        assert!(!live.profiles.contains_key("work"));
        assert!(!draft.profiles.contains_key("day"));
    }

    /// A draft-only profile that took the name a pending rename freed is not
    /// the saved profile of that name: deleting it removes it from the draft
    /// only, not the renamed saved profile.
    #[test]
    fn deleting_a_profile_that_took_a_freed_name_leaves_the_live_profile_alone() {
        let mut live = three_profiles();
        let mut draft = live.clone();
        draft
            .rename_profile_config("work", "office")
            .expect("free name");
        draft
            .add_profile("work".to_string(), tililix_core::Profile::default())
            .expect("a freed name");
        let mut renames = vec![("work".to_string(), "office".to_string())];
        let (live_before, draft_before) = (live.clone(), draft.clone());

        let deleted = delete_from_configs(&mut live, &mut draft, &mut renames, "work");

        assert_eq!(deleted, Ok(None), "only the draft has this profile");
        assert_eq!(
            live, live_before,
            "the saved \"work\" is the draft's \"office\""
        );
        assert!(!draft.profiles.contains_key("work"));
        assert_eq!(draft.profiles["office"], draft_before.profiles["office"]);
        assert_eq!(renames, [("work".to_string(), "office".to_string())]);
    }

    #[test]
    fn the_current_profile_is_the_override_else_the_default() {
        let config = three_profiles();
        assert_eq!(
            current_profile_name(Some("work"), &config).as_deref(),
            Some("work")
        );
        assert_eq!(
            current_profile_name(Some("gone"), &config).as_deref(),
            Some("default"),
            "a deleted override falls back to the default"
        );
        assert_eq!(
            current_profile_name(None, &config).as_deref(),
            Some("default")
        );
        let mut fallback = config.clone();
        fallback.default_profile = "missing".to_string();
        assert_eq!(
            current_profile_name(None, &fallback),
            None,
            "built-in fallback"
        );
        assert_eq!(current_profile_name(Some("gone"), &fallback), None);
    }

    /// A profile added in the draft and not applied yet is deleted from the
    /// draft alone: the live config never had it.
    #[test]
    fn deleting_a_profile_only_the_draft_has_removes_it_from_the_draft() {
        let mut live = three_profiles();
        let mut draft = live.clone();
        draft
            .add_profile("Profile".to_string(), tililix_core::Profile::default())
            .expect("a fresh name");
        let live_before = live.clone();

        let deleted = delete_from_configs(&mut live, &mut draft, &mut Vec::new(), "Profile");

        assert_eq!(deleted, Ok(None));
        assert!(!draft.profiles.contains_key("Profile"));
        assert_eq!(live, live_before);
    }

    /// The draft stops being dirty once it matches the live config with no
    /// rename pending, and only then.
    #[test]
    fn a_draft_back_to_the_live_config_has_nothing_to_apply() {
        let live = three_profiles();
        let draft = DraftState::new(live.clone());
        draft
            .config
            .borrow_mut()
            .add_profile("Profile".to_string(), tililix_core::Profile::default())
            .expect("a fresh name");
        draft.mark_dirty();
        draft.recheck_dirty(&live);
        assert!(draft.dirty.get(), "the added profile is pending");

        draft
            .config
            .borrow_mut()
            .delete_profile("Profile")
            .expect("not the default");
        draft
            .renames
            .borrow_mut()
            .push(("work".to_string(), "work".to_string()));
        draft.recheck_dirty(&live);
        assert!(draft.dirty.get(), "a rename is pending");

        draft.renames.borrow_mut().clear();
        draft.recheck_dirty(&live);
        assert!(!draft.dirty.get());
    }

    #[test]
    fn the_current_profile_follows_renames_and_reverts_to_its_saved_name() {
        let draft = DraftState::new(three_profiles());
        assert_eq!(*draft.current_profile.borrow(), None, "none until told");
        *draft.current_profile.borrow_mut() = Some("work".to_string());

        draft.follow_rename("home", "house");
        assert_eq!(draft.current_profile.borrow().as_deref(), Some("work"));

        draft.follow_rename("work", "night");
        draft
            .renames
            .borrow_mut()
            .push(("work".to_string(), "night".to_string()));
        assert_eq!(draft.current_profile.borrow().as_deref(), Some("night"));

        draft.revert_current_profile();
        assert_eq!(draft.current_profile.borrow().as_deref(), Some("work"));
    }

    /// A pending rename that freed a name another profile then took belongs
    /// to its own profile: renaming the newcomer again must keep it.
    #[test]
    fn renaming_a_profile_keeps_the_pending_rename_of_the_one_it_replaced() {
        let mut renames = Vec::new();
        record_rename(&mut renames, "a", "a", "t");
        record_rename(&mut renames, "b", "b", "a");
        record_rename(&mut renames, "a", "a", "c");
        record_rename(&mut renames, "a", "c", "cd");

        let pair = |old: &str, new: &str| (old.to_string(), new.to_string());
        assert_eq!(renames, [pair("a", "t"), pair("b", "a"), pair("a", "cd")]);
        assert_eq!(
            tililix_core::config::live_profile_name(&renames, "t").as_deref(),
            Some("a")
        );
        assert_eq!(
            tililix_core::config::live_profile_name(&renames, "cd").as_deref(),
            Some("b")
        );
    }

    /// Return in an entry row presses Apply only while it is enabled, i.e.
    /// while the draft holds edits.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh return_in_an_entry_row_presses_an_enabled_apply"]
    fn return_in_an_entry_row_presses_an_enabled_apply() {
        crate::test_display::init_test_display();
        libadwaita::init().expect("adw init");
        let row = adw::EntryRow::new();
        let apply = gtk4::Button::with_label("Apply");
        let clicks = Rc::new(Cell::new(0u32));
        let c = Rc::clone(&clicks);
        apply.connect_clicked(move |_| c.set(c.get() + 1));
        apply_on_entry_activated(&row, &apply);

        apply.set_sensitive(false);
        row.emit_by_name::<()>("entry-activated", &[]);
        assert_eq!(clicks.get(), 0, "nothing to apply, nothing pressed");

        apply.set_sensitive(true);
        row.emit_by_name::<()>("entry-activated", &[]);
        assert_eq!(clicks.get(), 1, "pending edits are applied");
    }

    /// The first preferences row titled `title` under `root`, if any.
    fn find_row(root: &impl IsA<gtk4::Widget>, title: &str) -> Option<gtk4::Widget> {
        fn walk(widget: &gtk4::Widget, title: &str) -> Option<gtk4::Widget> {
            if widget
                .downcast_ref::<adw::PreferencesRow>()
                .is_some_and(|row| row.title() == title)
            {
                return Some(widget.clone());
            }
            let mut child = widget.first_child();
            while let Some(c) = child {
                if let Some(found) = walk(&c, title) {
                    return Some(found);
                }
                child = c.next_sibling();
            }
            None
        }
        walk(root.upcast_ref(), title)
    }

    /// The first preferences row titled `title` under `root`.
    fn row_titled<T: IsA<gtk4::Widget>>(root: &impl IsA<gtk4::Widget>, title: &str) -> T {
        find_row(root, title)
            .and_then(|w| w.downcast().ok())
            .unwrap_or_else(|| panic!("no row titled {title:?}"))
    }

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh notifications_group_edits_the_draft"]
    fn notifications_group_edits_the_draft() {
        use crate::sound_picker::test_rows::{labels, select_label, selected_label, wait_for};
        use tililix_core::notify::SoundChoice;
        crate::test_display::init_test_display();
        libadwaita::init().expect("adw init");
        let mut config = three_profiles();
        let ding = std::path::PathBuf::from("/nonexistent/tililix/ding.oga");
        config
            .profiles
            .get_mut("work")
            .expect("work")
            .notifications
            .sound = SoundChoice::File(ding.clone());
        let draft = DraftState::new(config);
        let name = Rc::new(RefCell::new("work".to_string()));
        let profile = draft.config.borrow().profiles["work"].clone();
        let group = build_notifications_group(&profile, &name, &draft);
        let stored = || draft.config.borrow().profiles["work"].notifications.clone();
        assert_eq!(
            row_titled::<adw::SwitchRow>(&group, "Program Notifications")
                .subtitle()
                .as_deref(),
            Some("Notifications sent by programs (OSC 9/777)")
        );
        let sound_row = row_titled::<adw::ComboRow>(&group, "Notification Sound");
        assert_eq!(
            selected_label(&sound_row),
            "Custom File",
            "a stored file keeps its entry"
        );
        wait_for("the stored file's check", || {
            sound_row
                .subtitle()
                .is_some_and(|s| s.contains("can't be read"))
        });
        assert!(
            !labels(&sound_row).iter().any(|l| l == "Desktop Bell"),
            "the desktop bell is the bell's only"
        );
        assert!(!draft.dirty.get(), "building the group edits nothing");

        row_titled::<adw::SwitchRow>(&group, "Program Notifications").set_active(false);
        assert!(draft.dirty.get(), "an edit enables Apply");
        row_titled::<adw::SwitchRow>(&group, "Progress").set_active(false);
        let in_window =
            row_titled::<adw::SwitchRow>(&group, "Play Sound for In-Window Notifications");
        assert!(in_window.is_active(), "on by default");
        in_window.set_active(false);
        select_label(&sound_row, "None");
        let n = stored();
        assert_eq!(
            (n.desktop, n.progress, n.sound, n.in_window_sound),
            (false, false, SoundChoice::None, false)
        );
        select_label(&sound_row, "Custom File");
        assert_eq!(
            stored().sound,
            SoundChoice::File(ding),
            "the chosen file is kept while another entry is selected"
        );
        assert_eq!(
            draft.config.borrow().profiles["home"].notifications,
            Default::default(),
            "other profiles are untouched"
        );
    }

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh bell_group_edits_the_draft"]
    fn bell_group_edits_the_draft() {
        use crate::sound_picker::test_rows::{select_label, selected_label};
        use tililix_core::notify::{BellSettings, SoundChoice};
        crate::test_display::init_test_display();
        libadwaita::init().expect("adw init");
        let absent = SoundChoice::Theme("tililix-absent".into());
        let mut config = three_profiles();
        config
            .profiles
            .get_mut("work")
            .expect("work")
            .notifications
            .bell
            .sound = absent.clone();
        let draft = DraftState::new(config);
        let name = Rc::new(RefCell::new("work".to_string()));
        let profile = draft.config.borrow().profiles["work"].clone();
        let group = build_bell_group(&profile, &name, &draft);
        let stored = || {
            draft.config.borrow().profiles["work"]
                .notifications
                .bell
                .clone()
        };
        let sound = row_titled::<adw::ComboRow>(&group, "Sound");
        assert_eq!(
            selected_label(&sound),
            "Tililix absent (not in current theme)"
        );
        assert!(!draft.dirty.get(), "building the group edits nothing");

        select_label(&sound, "None");
        assert_eq!(stored().sound, SoundChoice::None);
        assert!(draft.dirty.get(), "an edit enables Apply");
        select_label(&sound, "Tililix absent (not in current theme)");
        assert_eq!(
            stored().sound,
            absent,
            "kept while another entry was selected"
        );
        select_label(&sound, "Desktop Bell");
        row_titled::<adw::SwitchRow>(&group, "Flash Header").set_active(true);
        row_titled::<adw::SwitchRow>(&group, "Show Indicator").set_active(false);
        assert_eq!(
            stored(),
            BellSettings {
                sound: SoundChoice::DesktopBell,
                flash: true,
                indicator: false
            }
        );
        assert_eq!(
            draft.config.borrow().profiles["home"].notifications,
            Default::default(),
            "other profiles are untouched"
        );
    }

    /// The reason is checked where the user reads it: in the open dialog,
    /// visible, mapped, given room and painted, not just set as a property.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh a_refused_profile_name_says_why"]
    fn a_refused_profile_name_says_why() {
        crate::test_display::init_test_display();
        libadwaita::init().expect("adw init");
        let home = std::env::temp_dir().join(format!("tililix-prefs-name-{}", std::process::id()));
        std::fs::create_dir_all(&home).expect("scratch config home");
        std::env::set_var("XDG_CONFIG_HOME", &home);
        assert!(crate::config_watcher::config_path().starts_with(&home));

        let app = crate::application::Application::default();
        let _ = app.seed_workspace();
        app.set_config_for_test(three_profiles());
        let window = crate::window::Window::new_empty(&app);
        window.present();
        let draft = DraftState::new(app.config());
        let dialog = open_preferences(&window, &draft, Some("work"));
        let nav = find_nav(dialog.upcast_ref()).expect("the navigation view");
        let page = nav.visible_page().expect("the editor page");
        let row = row_titled::<adw::EntryRow>(&page, "Name");
        let mut group = row.parent();
        while let Some(w) = group.clone().filter(|w| !w.is::<adw::PreferencesGroup>()) {
            group = w.parent();
        }
        let group: adw::PreferencesGroup = group.and_then(|g| g.downcast().ok()).expect("group");
        // The label on screen whose text is `text`, if one is drawn.
        let drawn = |text: &str| -> bool {
            let mut stack = vec![group.clone().upcast::<gtk4::Widget>()];
            while let Some(w) = stack.pop() {
                if let Some(label) = w.downcast_ref::<gtk4::Label>() {
                    if label.label() == text {
                        return label.is_mapped()
                            && label.width() > 0
                            && label.height() > 0
                            && painted(label.upcast_ref());
                    }
                }
                let mut c = w.first_child();
                while let Some(ch) = c {
                    c = ch.next_sibling();
                    stack.push(ch);
                }
            }
            false
        };

        let taken = "Another profile is already called “home”.";
        row.set_text("home");
        wait_for("the refusal", || row.has_css_class("error") && drawn(taken));
        assert!(row.has_css_class("error"));
        assert!(drawn(taken), "the reason is drawn above the row");
        row.set_text("  ");
        wait_for("the empty-name reason", || drawn("A profile needs a name."));
        assert!(drawn("A profile needs a name."));
        assert!(!drawn(taken), "only the current reason shows");
        assert!(draft.config.borrow().profiles.contains_key("work"));
        assert!(!draft.dirty.get(), "a refused name renames nothing");

        row.set_text("night");
        wait_for("the error to clear", || {
            !row.has_css_class("error") && !drawn("A profile needs a name.")
        });
        assert!(!row.has_css_class("error"), "a valid name clears the error");
        assert!(!drawn("A profile needs a name."));
        assert!(draft.config.borrow().profiles.contains_key("night"));
        assert!(draft.dirty.get());

        // The draft still holds "night" while the field shows a taken name:
        // Apply must not commit what the user no longer sees.
        let apply = {
            let mut stack = vec![page.clone().upcast::<gtk4::Widget>()];
            let mut found = None;
            while let Some(w) = stack.pop() {
                if let Some(b) = w.downcast_ref::<gtk4::Button>() {
                    if b.label().as_deref() == Some("Apply") {
                        found = Some(b.clone());
                        break;
                    }
                }
                let mut c = w.first_child();
                while let Some(ch) = c {
                    c = ch.next_sibling();
                    stack.push(ch);
                }
            }
            found.expect("the editor's Apply button")
        };
        assert!(apply.is_sensitive(), "a valid rename can be applied");
        row.set_text("home");
        wait_for("Apply to go off", || !apply.is_sensitive());
        assert!(!apply.is_sensitive(), "no Apply while the name is refused");
        apply.emit_clicked();
        assert!(
            !app.config().profiles.contains_key("night"),
            "a forced click (Ctrl+S) commits nothing"
        );
        row.set_text("night");
        wait_for("Apply to come back", || apply.is_sensitive());
        assert!(apply.is_sensitive(), "a valid name brings Apply back");

        dialog.force_close();
        let _ = std::fs::remove_dir_all(&home);
    }

    /// Leaving the profile editor with unapplied edits asks first; Cancel
    /// stays in the editor, Discard reverts the draft and goes back to the
    /// list. Leaving with no edits just goes back.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh leaving_the_editor_with_unapplied_changes_asks"]
    fn leaving_the_editor_with_unapplied_changes_asks() {
        crate::test_display::init_test_display();
        libadwaita::init().expect("adw init");
        let home = std::env::temp_dir().join(format!("tililix-prefs-back-{}", std::process::id()));
        std::fs::create_dir_all(&home).expect("scratch config home");
        std::env::set_var("XDG_CONFIG_HOME", &home);
        assert!(crate::config_watcher::config_path().starts_with(&home));

        let app = crate::application::Application::default();
        let _ = app.seed_workspace();
        app.set_config_for_test(three_profiles());
        let window = crate::window::Window::new_empty(&app);
        window.present();
        fn find<T: IsA<gtk4::Widget>>(widget: &gtk4::Widget, ok: &dyn Fn(&T) -> bool) -> Option<T> {
            if let Some(w) = widget.downcast_ref::<T>().filter(|w| ok(w)) {
                return Some(w.clone());
            }
            let mut child = widget.first_child();
            while let Some(current) = child {
                if let Some(w) = find(&current, ok) {
                    return Some(w);
                }
                child = current.next_sibling();
            }
            None
        }
        let alert = || find::<adw::AlertDialog>(window.upcast_ref(), &|_| true);
        let back = |page: &adw::NavigationPage| {
            find::<gtk4::Button>(page.upcast_ref(), &|b| {
                b.tooltip_text().as_deref() == Some("Back")
            })
            .expect("the editor's back button")
        };
        let open = || {
            let draft = DraftState::new(app.config());
            let dialog = open_preferences(&window, &draft, Some("work"));
            let nav = find_nav(dialog.upcast_ref()).expect("the navigation view");
            let page = nav.visible_page().expect("the editor page");
            (draft, dialog, nav, page)
        };

        let (_, dialog, nav, page) = open();
        back(&page).emit_clicked();
        wait_for("the list", || nav.visible_page().as_ref() != Some(&page));
        settle();
        assert!(alert().is_none(), "nothing to apply, nothing asked");
        assert_ne!(nav.visible_page().as_ref(), Some(&page), "back on the list");
        dialog.force_close();
        settle();

        let (draft, dialog, nav, page) = open();
        row_titled::<adw::EntryRow>(&page, "Name").set_text("night");
        settle();
        back(&page).emit_clicked();
        wait_for("the question", || alert().is_some());
        let question = alert().expect("the question");
        assert!(question.is_response_enabled("apply"));
        // Escape or the close button answer with the close response, Cancel.
        question.close();
        wait_for("the alert to go away", || alert().is_none());
        assert_eq!(nav.visible_page().as_ref(), Some(&page), "Cancel stays");

        row_titled::<adw::EntryRow>(&page, "Name").set_text("home");
        settle();
        back(&page).emit_clicked();
        wait_for("the question again", || alert().is_some());
        let question = alert().expect("the question again");
        assert!(
            !question.is_response_enabled("apply"),
            "no Apply while the name is refused"
        );
        // A button click: the response, then the alert closes.
        question.emit_by_name::<()>("response", &[&"discard"]);
        question.force_close();
        wait_for("the editor to be replaced", || dialog.parent().is_none());
        assert!(dialog.parent().is_none(), "replaced by a fresh list");
        assert!(!draft.dirty.get(), "the draft is reverted");
        assert!(draft.config.borrow().profiles.contains_key("work"));
        assert!(!draft.config.borrow().profiles.contains_key("night"));
        assert!(
            !app.config().profiles.contains_key("night"),
            "Discard applies nothing"
        );
        let _ = std::fs::remove_dir_all(&home);
    }

    /// Whether rendering `widget` alone puts more than a handful of distinct
    /// pixels down, i.e. it draws something rather than nothing.
    fn painted(widget: &gtk4::Widget) -> bool {
        let paintable = gtk4::WidgetPaintable::new(Some(widget));
        let snapshot = gtk4::Snapshot::new();
        let (w, h) = (widget.width(), widget.height());
        gtk4::prelude::PaintableExt::snapshot(&paintable, &snapshot, w.into(), h.into());
        let (Some(node), Some(renderer)) = (
            snapshot.to_node(),
            widget.native().and_then(|n| n.renderer()),
        ) else {
            return false;
        };
        let texture = renderer.render_texture(&node, None);
        let stride = texture.width() as usize * 4;
        let mut pixels = vec![0u8; stride * texture.height() as usize];
        texture.download(&mut pixels, stride);
        let distinct: std::collections::BTreeSet<&[u8; 4]> =
            pixels.as_chunks::<4>().0.iter().collect();
        distinct.len() > 8
    }

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh font_group_rows_edit_the_draft"]
    fn font_group_rows_edit_the_draft() {
        crate::test_display::init_test_display_with_test_fonts();
        libadwaita::init().expect("adw init");
        let draft = DraftState::new(three_profiles());
        let name = Rc::new(RefCell::new("work".to_string()));
        let profile = draft.config.borrow().profiles["work"].clone();
        let group = build_font_group(
            &profile,
            &name,
            &draft,
            &Rc::default(),
            fake_lister(Rc::default()),
            no_chooser(),
        );
        let rows = all_of::<adw::PreferencesRow>(group.upcast_ref());
        let order: Vec<usize> = ["Font", "Size", "Ligatures", "Font Features"]
            .iter()
            .map(|title| {
                rows.iter()
                    .position(|r| r.title() == *title)
                    .unwrap_or_else(|| panic!("no row {title:?}"))
            })
            .collect();
        assert!(order.is_sorted(), "rows out of order: {order:?}");

        let size = row_titled::<adw::SpinRow>(&group, "Size");
        assert!(
            size.has_css_class(FONT_SIZE_ROW_CLASS),
            "the shared Size row, which the first-run setup shows too"
        );
        let range = size.adjustment();
        assert_eq!(
            (range.lower(), range.upper(), range.step_increment()),
            (4.0, 72.0, 0.5),
            "the config's clamp, by half points"
        );
        assert_eq!(size.value(), 12.0);
        let ligatures = row_titled::<adw::SwitchRow>(&group, "Ligatures");
        assert!(ligatures.is_active(), "on by default");
        assert!(
            !ligatures.property::<bool>("use-markup"),
            "the subtitle's -> is text"
        );
        assert!(!draft.dirty.get(), "building the group edits nothing");

        size.set_value(13.5);
        assert!(draft.dirty.get(), "an edit enables Apply");
        ligatures.set_active(false);
        let work = draft.config.borrow().profiles["work"].clone();
        assert_eq!((work.font_size, work.ligatures), (13.5, false));
        assert_eq!(
            draft.config.borrow().profiles["home"],
            tililix_core::Profile::default(),
            "other profiles are untouched"
        );

        let stored = tililix_core::Profile {
            font_size: 9.5,
            ..tililix_core::Profile::default()
        };
        let group = build_font_group(
            &stored,
            &name,
            &draft,
            &Rc::default(),
            fake_lister(Rc::default()),
            no_chooser(),
        );
        assert_eq!(row_titled::<adw::SpinRow>(&group, "Size").value(), 9.5);
    }

    /// The first [`adw::NavigationView`] under `root`.
    fn find_nav(root: &gtk4::Widget) -> Option<adw::NavigationView> {
        if let Some(nav) = root.downcast_ref::<adw::NavigationView>() {
            return Some(nav.clone());
        }
        let mut child = root.first_child();
        while let Some(c) = child {
            if let Some(found) = find_nav(&c) {
                return Some(found);
            }
            child = c.next_sibling();
        }
        None
    }

    /// The slider of the row titled `title` under `page`.
    fn slider_of(page: &impl IsA<gtk4::Widget>, title: &str) -> gtk4::Scale {
        let row: gtk4::Widget = row_titled::<adw::ActionRow>(page, title).upcast();
        find_widget::<gtk4::Scale>(&row).unwrap_or_else(|| panic!("no slider in {title:?}"))
    }

    /// An app on a scratch config home with `config` live, and its General page over a draft.
    fn general_page_on(
        tag: &str,
        config: tililix_core::Config,
    ) -> (
        crate::application::Application,
        Rc<DraftState>,
        adw::PreferencesPage,
        std::path::PathBuf,
    ) {
        crate::test_display::init_test_display();
        libadwaita::init().expect("adw init");
        let home = std::env::temp_dir().join(format!("tililix-prefs-{tag}-{}", std::process::id()));
        std::fs::create_dir_all(&home).expect("scratch config home");
        std::env::set_var("XDG_CONFIG_HOME", &home);
        let app = crate::application::Application::default();
        let _ = app.seed_workspace();
        app.set_config_for_test(config);
        let draft = DraftState::new(app.config());
        let page = build_general_page(&app, &draft, Rc::new(|_| {}));
        (app, draft, page, home)
    }

    /// A General-page slider reaches 37 %, shows it as a percentage, and never writes the
    /// config for a programmatic `set_value` (a stored 0.905 stays 0.905).
    fn check_general_slider(
        tag: &str,
        title: &str,
        get: fn(&tililix_core::AppearanceConfig) -> f64,
        set: fn(&mut tililix_core::AppearanceConfig, f64),
    ) {
        let mut config = three_profiles();
        set(&mut config.appearance, 0.905);
        let (app, draft, page, home) = general_page_on(tag, config);
        let scale = slider_of(&page, title);
        scale.set_value(0.5);
        scale.set_value(0.905);
        settle();
        assert_eq!(get(&app.config().appearance), 0.905, "{title}: live config");
        assert_eq!(
            get(&draft.config.borrow().appearance),
            0.905,
            "{title}: draft"
        );

        crate::preferences::percent_scale::user_drag(&scale, 0.37);
        settle();
        assert_eq!(get(&app.config().appearance), 0.37, "{title}: live config");
        assert_eq!(
            get(&draft.config.borrow().appearance),
            0.37,
            "{title}: draft"
        );
        assert_eq!(
            crate::preferences::percent_scale::format_percent(scale.value()),
            "37%"
        );
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh the_tint_slider_reaches_37_percent"]
    fn the_tint_slider_reaches_37_percent_and_set_value_writes_nothing() {
        crate::test_display::init_test_display();
        libadwaita::init().expect("adw init");
        let home = std::env::temp_dir().join(format!("tililix-prefs-tint-{}", std::process::id()));
        std::fs::create_dir_all(&home).expect("scratch config home");
        std::env::set_var("XDG_CONFIG_HOME", &home);
        let app = crate::application::Application::default();
        let _ = app.seed_workspace();
        let mut config = three_profiles();
        config
            .profiles
            .get_mut("default")
            .expect("the default profile")
            .context_tint = 0.905;
        app.set_config_for_test(config.clone());
        let draft = DraftState::new(config.clone());
        let page = build_profile_editor(
            "default",
            &config,
            &app,
            &draft,
            &adw::NavigationView::new(),
            &adw::Dialog::new(),
        );
        let scale = slider_of(&page, "Context Tint Strength");
        let tint = || draft.config.borrow().profiles["default"].context_tint;
        scale.set_value(0.5);
        scale.set_value(0.905);
        assert_eq!(tint(), 0.905, "set_value does not touch the draft");
        assert!(!draft.dirty.get(), "nor does it enable Apply");

        crate::preferences::percent_scale::user_drag(&scale, 0.37);
        assert!((tint() - 0.37).abs() < 1e-6, "{}", tint());
        assert!(draft.dirty.get(), "a user edit enables Apply");
        assert_eq!(
            crate::preferences::percent_scale::format_percent(scale.value()),
            "37%"
        );
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh the_text_transparency_slider_reaches_37_percent"]
    fn the_text_transparency_slider_reaches_37_percent_and_set_value_writes_nothing() {
        check_general_slider(
            "transparency-37",
            "Text Transparency",
            |a| a.unfocused_text_transparency,
            |a, v| a.unfocused_text_transparency = v,
        );
    }

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh the_text_desaturation_slider_reaches_37_percent"]
    fn the_text_desaturation_slider_reaches_37_percent_and_set_value_writes_nothing() {
        check_general_slider(
            "desaturation-37",
            "Text Desaturation",
            |a| a.unfocused_text_desaturation,
            |a, v| a.unfocused_text_desaturation = v,
        );
    }

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh the_opacity_slider_reaches_37_percent"]
    fn the_opacity_slider_reaches_37_percent_and_set_value_writes_nothing() {
        check_general_slider(
            "opacity-37",
            "Background Opacity",
            |a| a.background_opacity,
            |a, v| a.background_opacity = v,
        );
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

    /// Longest a test waits for a condition; only reached when it fails.
    const WAIT: std::time::Duration = std::time::Duration::from_secs(10);

    /// Runs the main loop until `done` holds, failing after [`WAIT`].
    fn wait_for(what: &str, done: impl FnMut() -> bool) {
        assert!(
            crate::presenter::test_support::pump_until(WAIT, done),
            "timed out waiting for {what}"
        );
    }

    /// Waits out the config write's 500 ms delay, to show that none came.
    fn wait_no_write() {
        crate::presenter::test_support::pump_for(std::time::Duration::from_millis(600));
    }

    /// Shows Preferences and waits until it is on screen.
    fn open_preferences(
        window: &crate::window::Window,
        draft: &Rc<DraftState>,
        profile: Option<&str>,
    ) -> adw::Dialog {
        let dialog = show_preferences_from_draft(window, draft, profile);
        wait_for("Preferences to show", || dialog.is_mapped());
        settle();
        dialog
    }

    /// Waits for `window` to be on screen.
    fn wait_mapped(window: &impl IsA<gtk4::Widget>) {
        wait_for("the window to map", || window.is_mapped());
        settle();
    }

    /// The Shaders section is the last titled section of the profile page; only the
    /// Clone/Delete buttons follow it.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh shaders_is_the_last_section"]
    fn shaders_is_the_last_section() {
        crate::test_display::init_test_display();
        libadwaita::init().expect("adw init");
        let home = std::env::temp_dir().join(format!("tililix-prefs-order-{}", std::process::id()));
        std::fs::create_dir_all(&home).expect("scratch config home");
        std::env::set_var("XDG_CONFIG_HOME", &home);
        assert!(crate::config_watcher::config_path().starts_with(&home));

        let app = crate::application::Application::default();
        let _ = app.seed_workspace();
        app.set_config_for_test(three_profiles());
        let window = crate::window::Window::new_empty(&app);
        window.present();
        let draft = DraftState::new(app.config());
        let dialog = open_preferences(&window, &draft, Some("work"));
        let nav = find_nav(dialog.upcast_ref()).expect("the navigation view");
        let page = nav.visible_page().expect("the editor page");
        let mut titles = Vec::new();
        let mut stack = vec![page.upcast::<gtk4::Widget>()];
        while let Some(widget) = stack.pop() {
            if let Some(group) = widget.downcast_ref::<adw::PreferencesGroup>() {
                titles.push(group.title().to_string());
                continue;
            }
            let mut children = Vec::new();
            let mut child = widget.first_child();
            while let Some(c) = child {
                child = c.next_sibling();
                children.push(c);
            }
            stack.extend(children.into_iter().rev());
        }
        let titled: Vec<&str> = titles
            .iter()
            .map(String::as_str)
            .filter(|t| !t.is_empty())
            .collect();
        assert_eq!(titled.last(), Some(&"Shaders"), "{titled:?}");
        assert!(titled.contains(&"Appearance") && titled.contains(&"Shell"));
        assert_eq!(
            titles.last().map(String::as_str),
            Some(""),
            "the actions close the page"
        );

        dialog.force_close();
        let _ = std::fs::remove_dir_all(&home);
    }

    /// Clicking Apply disables it; the keyboard focus it held must land back
    /// inside the editor page, or Escape no longer reaches the navigation
    /// view and stops going back to the profile list.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh applying_keeps_the_focus_in_the_editor"]
    fn applying_keeps_the_focus_in_the_editor() {
        crate::test_display::init_test_display();
        libadwaita::init().expect("adw init");
        let home = std::env::temp_dir().join(format!("tililix-prefs-esc-{}", std::process::id()));
        std::fs::create_dir_all(&home).expect("scratch config home");
        std::env::set_var("XDG_CONFIG_HOME", &home);
        assert!(crate::config_watcher::config_path().starts_with(&home));

        let app = crate::application::Application::default();
        let _ = app.seed_workspace();
        app.set_config_for_test(three_profiles());
        let window = crate::window::Window::new_empty(&app);
        window.present();

        let draft = DraftState::new(app.config());
        let dialog = open_preferences(&window, &draft, Some("work"));
        draft
            .config
            .borrow_mut()
            .profiles
            .get_mut("work")
            .expect("work")
            .font_size = 30.0;
        draft.mark_dirty();
        let apply = draft.apply_buttons.borrow()[0].clone();
        assert!(apply.grab_focus(), "precondition: Apply takes the focus");

        apply.emit_clicked();
        settle();

        assert!(!apply.is_sensitive(), "nothing left to apply");
        let nav = find_nav(dialog.upcast_ref()).expect("the navigation view");
        let page = nav.visible_page().expect("the editor page");
        let focus = gtk4::prelude::GtkWindowExt::focus(&window).expect("something holds the focus");
        assert!(
            focus.is_sensitive() && focus.is_ancestor(&page),
            "the focus left the editor: {focus:?}"
        );

        dialog.force_close();
        let _ = std::fs::remove_dir_all(&home);
    }

    /// Confirming deletes the profile from the live config and the file at
    /// once, leaves other staged edits staged, and reopens the profile list;
    /// cancelling changes nothing.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh a_confirmed_deletion_is_saved_at_once"]
    fn a_confirmed_deletion_is_saved_at_once() {
        crate::test_display::init_test_display();
        libadwaita::init().expect("adw init");
        // The app saves the config under XDG_CONFIG_HOME: keep it off the
        // developer's own file.
        let home = std::env::temp_dir().join(format!("tililix-prefs-{}", std::process::id()));
        std::fs::create_dir_all(&home).expect("scratch config home");
        std::env::set_var("XDG_CONFIG_HOME", &home);
        let config_file = crate::config_watcher::config_path();
        assert!(config_file.starts_with(&home));

        let app = crate::application::Application::default();
        let _ = app.seed_workspace();
        app.set_config_for_test(three_profiles());
        let window = crate::window::Window::new_empty(&app);
        window.present();

        let draft = DraftState::new(app.config());
        draft
            .config
            .borrow_mut()
            .profiles
            .get_mut("home")
            .expect("home")
            .font_size = 30.0;
        draft.mark_dirty();
        let dialog = show_preferences_from_draft(&window, &draft, Some("work"));

        let cancelled = confirm_profile_deletion(&app, &draft, &dialog, "work".to_string());
        cancelled.emit_by_name::<()>("response", &[&"cancel"]);
        assert!(
            app.config().profiles.contains_key("work"),
            "cancel keeps it"
        );
        assert!(draft.config.borrow().profiles.contains_key("work"));

        let confirmed = confirm_profile_deletion(&app, &draft, &dialog, "work".to_string());
        confirmed.emit_by_name::<()>("response", &[&"delete"]);
        assert!(!app.config().profiles.contains_key("work"), "deleted live");
        assert!(!draft.config.borrow().profiles.contains_key("work"));
        assert_ne!(app.config().profiles["home"].font_size, 30.0);
        assert_eq!(draft.config.borrow().profiles["home"].font_size, 30.0);
        assert!(draft.dirty.get(), "the other edit is still pending");

        let reopened = window.visible_dialog().expect("the preferences reopened");
        assert_ne!(reopened, dialog, "a fresh dialog replaced the editor's");
        let nav = find_nav(reopened.upcast_ref()).expect("its navigation view");
        assert_eq!(
            nav.visible_page().map(|p| p.title().to_string()).as_deref(),
            Some("Preferences"),
            "the profile list is shown"
        );

        // The write is debounced by 500 ms.
        wait_for("the deletion on disk", || {
            std::fs::read_to_string(&config_file)
                .ok()
                .and_then(|text| text.parse::<toml::Table>().ok())
                .is_some_and(|saved| {
                    saved
                        .get("profiles")
                        .and_then(|p| p.as_table())
                        .is_some_and(|p| !p.contains_key("work"))
                })
        });
        let saved = std::fs::read_to_string(&config_file).expect("config written");
        let saved: toml::Table = saved.parse().expect("valid TOML");
        let profiles = saved["profiles"].as_table().expect("profiles table");
        assert!(!profiles.contains_key("work"), "deleted on disk");
        assert!(profiles.contains_key("home"));
        let home_size = profiles["home"].get("font_size").and_then(|v| v.as_float());
        assert_ne!(home_size, Some(30.0), "the staged edit is not on disk");

        reopened.force_close();
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn accent_labels_follow_the_setting_order() {
        use tililix_core::notify::AccentColor;
        assert_eq!(accent_label(AccentColor::ALL[0]), "Theme (auto)");
        assert_eq!(accent_label(AccentColor::ALL[2]), "Green");
        assert_eq!(accent_label(AccentColor::ALL[13]), "System");
    }

    #[test]
    fn combo_labels_follow_the_enum_order() {
        use tililix_core::clipboard::ClipboardPolicy;
        use tililix_core::notify::{Routing, ToastPosition};
        let positions: Vec<String> = ToastPosition::ALL
            .into_iter()
            .map(toast_position_label)
            .collect();
        assert_eq!(
            positions,
            [
                "Top Left",
                "Top Center",
                "Top Right",
                "Bottom Left",
                "Bottom Center",
                "Bottom Right"
            ]
        );
        let policies: Vec<String> = ClipboardPolicy::ALL
            .into_iter()
            .map(clipboard_policy_label)
            .collect();
        assert_eq!(policies, ["Allow", "Ask", "Deny"]);
        assert_eq!(routing_label(Routing::ALL[1]), "Tililix First");
    }

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh the_notifications_group_applies_and_saves_global_settings"]
    fn the_notifications_group_applies_and_saves_global_settings() {
        use tililix_core::notify::{GlobalNotificationSettings, Routing, ToastPosition};
        crate::test_display::init_test_display();
        libadwaita::init().expect("adw init");
        // The app saves under XDG_CONFIG_HOME: keep it off the developer's file.
        let home =
            std::env::temp_dir().join(format!("tililix-prefs-global-{}", std::process::id()));
        std::fs::create_dir_all(&home).expect("scratch config home");
        std::env::set_var("XDG_CONFIG_HOME", &home);
        let config_file = crate::config_watcher::config_path();
        assert!(config_file.starts_with(&home));
        // Content the save must keep: a comment, a table no writer owns, and an
        // old `[notifications]` table it must replace, not duplicate.
        std::fs::create_dir_all(config_file.parent().expect("a config dir")).expect("config dir");
        std::fs::write(
            &config_file,
            "# my notes\n[future]\nkey = 1\n\n\
             [notifications]\nrouting = \"system-only\"\n",
        )
        .expect("seed config");

        let app = crate::application::Application::default();
        let _ = app.seed_workspace();
        app.set_config_for_test(three_profiles());
        let draft = DraftState::new(app.config());
        let group = build_global_notifications_group(&app, &draft);
        let position = row_titled::<adw::ComboRow>(&group, "Notification Position");
        let routing = row_titled::<adw::ComboRow>(&group, "Notification Destination");
        let chips: Vec<gtk4::ToggleButton> = all_of::<gtk4::ToggleButton>(group.upcast_ref())
            .into_iter()
            .filter(|c| c.has_css_class(ACCENT_CHIP_CLASS))
            .collect();
        assert_eq!(chips.len(), 14, "one chip per accent, as the setup shows");
        assert!(draft.accent.borrow().is_some(), "kept for Apply's repaint");
        assert_eq!(
            (
                position.selected(),
                routing.selected(),
                chips[0].is_active()
            ),
            (2, 0, true),
            "the defaults: top right, automatic, theme"
        );
        assert!(position.subtitle().is_some_and(|s| !s.is_empty()));
        assert_eq!(
            routing.subtitle().as_deref(),
            Some(routing_subtitle(Routing::ALL[0]).as_str())
        );

        position.set_selected(4);
        routing.set_selected(1);
        chips
            .iter()
            .find(|c| c.tooltip_text().as_deref() == Some("Blue"))
            .expect("the blue chip")
            .set_active(true);
        let want = GlobalNotificationSettings {
            toast_position: ToastPosition::BottomCenter,
            routing: Routing::PreferInWindow,
            accent_color: tililix_core::notify::AccentColor::Blue,
        };
        assert_eq!(app.notifications_global(), want, "applied at once");
        assert_eq!(
            draft.config.borrow().notifications,
            want,
            "the draft follows"
        );
        assert_eq!(
            routing.subtitle().as_deref(),
            Some(routing_subtitle(Routing::ALL[1]).as_str())
        );

        // The write is debounced by 500 ms.
        wait_for("the settings on disk", || {
            std::fs::read_to_string(&config_file)
                .is_ok_and(|text| tililix_core::Config::from_toml(&text).0.notifications == want)
        });
        let saved = std::fs::read_to_string(&config_file).expect("config written");
        let (parsed, warnings) = tililix_core::Config::from_toml(&saved);
        assert!(warnings.is_empty(), "{warnings:?}\n{saved}");
        assert_eq!(parsed.notifications, want, "{saved}");
        assert_eq!(parsed.default_profile, "default", "{saved}");
        assert!(saved.contains("# my notes"), "comments are kept: {saved}");
        assert!(saved.contains("[future]"), "other tables are kept: {saved}");
        assert_eq!(saved.matches("[notifications]").count(), 1, "{saved}");

        // Back to the defaults: the table goes, nothing else does.
        position.set_selected(2);
        routing.set_selected(0);
        chips[0].set_active(true);
        wait_for("the defaults on disk", || {
            std::fs::read_to_string(&config_file).is_ok_and(|text| {
                tililix_core::Config::from_toml(&text).0.notifications
                    == GlobalNotificationSettings::default()
            })
        });
        let saved = std::fs::read_to_string(&config_file).expect("config written");
        let (parsed, _) = tililix_core::Config::from_toml(&saved);
        assert_eq!(
            parsed.notifications,
            GlobalNotificationSettings::default(),
            "{saved}"
        );
        assert!(!saved.contains("[notifications]"), "{saved}");
        assert!(saved.contains("# my notes") && saved.contains("[future]"));
        let _ = std::fs::remove_dir_all(&home);
    }

    /// The Default Terminal group: hidden without `xdg-terminal-exec`; with one, the button and
    /// subtitle follow the real state; it acts at once, outside the draft; a failure is a toast.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh default_terminal_group"]
    fn default_terminal_group_hides_when_unsupported_and_acts_outside_the_draft() {
        use crate::default_terminal::test_support::{serial, Sandbox};
        crate::test_display::init_test_display();
        libadwaita::init().expect("adw init");
        let _serial = serial();
        let button_of = |group: &adw::PreferencesGroup| {
            find_widget::<gtk4::Button>(group.upcast_ref()).expect("the row's button")
        };

        // No xdg-terminal-exec on PATH: nothing to show. One drain of the context is enough
        // because there is no subprocess to wait for.
        let bare = Sandbox::new("group-bare", "");
        let silent: Rc<dyn Fn(adw::Toast)> = Rc::new(|_| {});
        let group = build_default_terminal_group(Rc::new(bare.env.clone()), Rc::clone(&silent));
        while glib::MainContext::default().iteration(false) {}
        assert!(!group.is_visible(), "unsupported desktops show nothing");

        // Supported, another terminal is the default.
        let sandbox = Sandbox::new("group-fake", "");
        sandbox.install_list_reader();
        sandbox.write_config("xdg-terminals.list", b"org.example.Other.desktop\n");
        let toasts = Rc::new(RefCell::new(Vec::<String>::new()));
        let sink = Rc::clone(&toasts);
        let toast: Rc<dyn Fn(adw::Toast)> = Rc::new(move |t| {
            sink.borrow_mut()
                .push(t.title().map(|s| s.to_string()).unwrap_or_default())
        });
        let draft = DraftState::new(three_profiles());
        let group = build_default_terminal_group(Rc::new(sandbox.env.clone()), toast);
        wait_for("the status read", || group.is_visible());
        let row = find_widget::<adw::ActionRow>(group.upcast_ref()).expect("the row");
        let button = button_of(&group);
        assert_eq!(button.label().as_deref(), Some("Use Tililix"));
        assert_eq!(row.subtitle().as_deref(), Some("Another terminal"));

        button.emit_clicked();
        assert!(!button.is_sensitive(), "off while working");
        wait_for("Restore Previous", || {
            button.is_sensitive() && button.label().as_deref() == Some("Restore Previous")
        });
        assert_eq!(row.subtitle().as_deref(), Some("Tililix"));
        assert!(toasts.borrow().is_empty(), "success shows no toast");
        assert!(
            !draft.dirty.get(),
            "the draft, and so Apply and Cancel, never saw it"
        );

        button.emit_clicked();
        wait_for("Use Tililix again", || {
            button.is_sensitive() && button.label().as_deref() == Some("Use Tililix")
        });
        assert_eq!(
            sandbox.read_config("xdg-terminals.list"),
            Some(b"org.example.Other.desktop\n".to_vec()),
            "restored byte for byte"
        );

        // A system that keeps naming another terminal: the click fails with a toast and the
        // button comes back.
        let failing = Sandbox::new("group-fail", "");
        failing.install_fixed("org.example.Other.desktop");
        let sink = Rc::clone(&toasts);
        let toast: Rc<dyn Fn(adw::Toast)> = Rc::new(move |t| {
            sink.borrow_mut()
                .push(t.title().map(|s| s.to_string()).unwrap_or_default())
        });
        let group = build_default_terminal_group(Rc::new(failing.env.clone()), toast);
        wait_for("the status read", || group.is_visible());
        let button = button_of(&group);
        button.emit_clicked();
        let expected =
            crate::default_terminal::Error::Verify(crate::default_terminal::Backend::Xdg).message();
        wait_for("the failure toast", || toasts.borrow().contains(&expected));
        wait_for("the button back", || button.is_sensitive());
        assert_eq!(button.label().as_deref(), Some("Use Tililix"));
    }

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh an_appearance_edit_on_the_general_page_is_saved"]
    fn an_appearance_edit_on_the_general_page_is_saved() {
        crate::test_display::init_test_display();
        libadwaita::init().expect("adw init");
        let home =
            std::env::temp_dir().join(format!("tililix-prefs-appearance-{}", std::process::id()));
        std::fs::create_dir_all(&home).expect("scratch config home");
        std::env::set_var("XDG_CONFIG_HOME", &home);
        let config_file = crate::config_watcher::config_path();
        assert!(config_file.starts_with(&home));
        std::fs::create_dir_all(config_file.parent().expect("a config dir")).expect("config dir");
        std::fs::write(&config_file, "# my notes\n[future]\nkey = 1\n").expect("seed config");

        let app = crate::application::Application::default();
        let _ = app.seed_workspace();
        app.set_config_for_test(three_profiles());
        let draft = DraftState::new(app.config());
        let page = build_general_page(&app, &draft, Rc::new(|_| {}));
        row_titled::<adw::SwitchRow>(&page, "Inner Border").set_active(false);
        row_titled::<adw::SwitchRow>(&page, "Show Size While Resizing").set_active(false);
        row_titled::<adw::SwitchRow>(&page, "Confirm Copies").set_active(false);
        let blur = row_titled::<adw::SwitchRow>(&page, "Blur Background");
        assert!(blur.is_sensitive(), "the default opacity is translucent");
        blur.set_active(false);
        let applied = app.config().appearance;
        assert!(!applied.context_border, "applied at once");
        assert!(!applied.size_hint && !applied.copy_toast, "applied at once");
        assert!(!applied.background_blur, "applied at once");
        let opacity: gtk4::Widget =
            row_titled::<adw::ActionRow>(&page, "Background Opacity").upcast();
        let scale = find_widget::<gtk4::Scale>(&opacity).expect("the opacity scale");
        crate::preferences::percent_scale::user_drag(&scale, 1.0);
        assert!(!blur.is_sensitive(), "blur means nothing at full opacity");
        crate::preferences::percent_scale::user_drag(&scale, 0.8);
        assert!(blur.is_sensitive());

        // The write is debounced by 500 ms.
        wait_for("the appearance on disk", || {
            std::fs::read_to_string(&config_file).is_ok_and(|text| {
                let a = tililix_core::Config::from_toml(&text).0.appearance;
                !a.context_border && !a.size_hint && !a.copy_toast && !a.background_blur
            })
        });
        let saved = std::fs::read_to_string(&config_file).expect("config written");
        let (parsed, _) = tililix_core::Config::from_toml(&saved);
        assert!(!parsed.appearance.context_border, "saved: {saved}");
        assert!(
            !parsed.appearance.size_hint && !parsed.appearance.copy_toast,
            "saved: {saved}"
        );
        assert!(!parsed.appearance.background_blur, "saved: {saved}");
        assert!(
            saved.contains("# my notes") && saved.contains("[future]"),
            "{saved}"
        );
        assert_eq!(parsed.default_profile, "default", "{saved}");
        let _ = std::fs::remove_dir_all(&home);
    }

    /// The first [`adw::Banner`] under `root`.
    fn find_banner(root: &gtk4::Widget) -> Option<adw::Banner> {
        if let Some(banner) = root.downcast_ref::<adw::Banner>() {
            return Some(banner.clone());
        }
        let mut child = root.first_child();
        while let Some(c) = child {
            if let Some(found) = find_banner(&c) {
                return Some(found);
            }
            child = c.next_sibling();
        }
        None
    }

    /// A save the file refuses shows why in the open dialog and leaves the
    /// file as it was; the next save that succeeds hides the banner.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh a_failed_save_shows_a_banner_in_preferences"]
    fn a_failed_save_shows_a_banner_in_preferences() {
        crate::test_display::init_test_display();
        libadwaita::init().expect("adw init");
        let home =
            std::env::temp_dir().join(format!("tililix-prefs-banner-{}", std::process::id()));
        std::env::set_var("XDG_CONFIG_HOME", &home);
        let config_file = crate::config_watcher::config_path();
        assert!(config_file.starts_with(&home));
        std::fs::create_dir_all(config_file.parent().expect("config dir")).expect("config dir");
        std::fs::write(&config_file, "appearance = 3\n").expect("seed config");

        let app = crate::application::Application::default();
        let _ = app.seed_workspace();
        app.set_config_for_test(three_profiles());
        let window = crate::window::Window::new_empty(&app);
        window.present();
        let draft = DraftState::new(app.config());
        let dialog = open_preferences(&window, &draft, None);
        let banner = find_banner(dialog.upcast_ref()).expect("the save banner");
        assert!(!banner.is_revealed(), "nothing failed yet");

        row_titled::<adw::SwitchRow>(&dialog, "Inner Border").set_active(false);
        wait_for("the failure banner", || banner.is_revealed());
        assert!(banner.is_revealed(), "the failure is shown");
        assert!(!banner.uses_markup(), "the key path is shown as plain text");
        assert_eq!(
            banner.title(),
            "Settings couldn't be saved: config.toml has an unexpected value for \
             appearance (a table was expected)"
        );
        assert_eq!(
            std::fs::read_to_string(&config_file).expect("config"),
            "appearance = 3\n",
            "the file is left as it was"
        );

        std::fs::write(&config_file, "").expect("repair config");
        row_titled::<adw::SwitchRow>(&dialog, "Inner Border").set_active(true);
        wait_for("the banner to clear", || !banner.is_revealed());
        assert!(!banner.is_revealed(), "a successful save clears it");

        dialog.force_close();
        let _ = std::fs::remove_dir_all(&home);
    }

    /// With no Preferences dialog open, a failed save shows one toast in the
    /// window, not one per save.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh a_failed_save_without_preferences_shows_a_toast"]
    fn a_failed_save_without_preferences_shows_a_toast() {
        crate::test_display::init_test_display();
        libadwaita::init().expect("adw init");
        let home = std::env::temp_dir().join(format!("tililix-prefs-toast-{}", std::process::id()));
        std::env::set_var("XDG_CONFIG_HOME", &home);
        let config_file = crate::config_watcher::config_path();
        assert!(config_file.starts_with(&home));
        std::fs::create_dir_all(config_file.parent().expect("config dir")).expect("config dir");
        std::fs::write(&config_file, "appearance = 3\n").expect("seed config");

        let app = crate::application::Application::default();
        let _ = app.seed_workspace();
        app.set_config_for_test(three_profiles());
        let window = crate::window::Window::new_empty(&app);
        app.register_window(tililix_core::WindowId(uuid::Uuid::new_v4()), &window);
        window.present();
        wait_mapped(&window);
        let (layer, _) = window.toast_layer_and_overview();
        let position = app.notifications_global().toast_position;
        let shown = || {
            layer.stack_at(position).map_or(0, |stack| {
                let mut n = 0;
                let mut child = stack.first_child();
                while let Some(c) = child {
                    n += 1;
                    child = c.next_sibling();
                }
                n
            })
        };
        assert_eq!(shown(), 0);

        for border in [false, true] {
            let mut config = app.config();
            config.appearance.context_border = border;
            app.apply_and_persist_config(config);
            if border {
                // Time wait: the second save must not add a toast, and it fails after
                // the 500 ms write delay.
                wait_no_write();
            } else {
                wait_for("the failure toast", || shown() == 1);
            }
        }
        assert_eq!(shown(), 1, "one toast for the failure, not one per save");
        assert_eq!(
            std::fs::read_to_string(&config_file).expect("config"),
            "appearance = 3\n"
        );
        let _ = std::fs::remove_dir_all(&home);
    }

    use font_features::PREVIEW_ARROW;
    use tililix_core::FeatureTag;
    use tililix_render::types::FeatureInfo;

    /// A tag the tests know to be valid.
    fn tag(s: &str) -> FeatureTag {
        FeatureTag::parse(s).expect("a valid tag")
    }

    /// A listed feature changing `changes`.
    fn info(t: &[u8; 4], name: &str, changes: &[&str]) -> FeatureInfo {
        FeatureInfo {
            tag: *t,
            name: name.to_string(),
            preview: changes.join(" "),
            changes: changes.iter().map(|c| c.to_string()).collect(),
            aliases: Vec::new(),
        }
    }

    /// What Fira Code lists for `cv01` (a), `cv03`/`cv04` (i), `ss01` (r)
    /// and `zero`, plus the ligature tag `calt` and a malformed tag, which
    /// the editor must hide.
    fn listed() -> Vec<FeatureInfo> {
        vec![
            info(b"calt", "Contextual Alternates", &["->"]),
            info(b"cv01", "Character Variant 1", &["a"]),
            info(b"cv03", "Character Variant 3", &["i"]),
            info(b"cv04", "Character Variant 4", &["i"]),
            info(b"ss01", "Stylistic Set 1", &["r"]),
            info(b"zero", "Slashed Zero", &["0"]),
            info(b"s s1", "Broken", &["x"]),
        ]
    }

    /// The preview label of a switch row: its text and each Pango
    /// `font-features` attribute as (value, start, end).
    fn preview_of(row: &impl IsA<gtk4::Widget>) -> (String, Vec<(String, u32, u32)>, gtk4::Label) {
        let label = all_labels(row.upcast_ref())
            .into_iter()
            .find(|l| l.has_css_class("feature-preview"))
            .expect("a preview label");
        let features = label
            .attributes()
            .map(|attrs| attrs.attributes())
            .unwrap_or_default()
            .into_iter()
            .filter_map(|attr| {
                let (start, end) = (attr.start_index(), attr.end_index());
                attr.downcast_ref::<gtk4::pango::AttrFontFeatures>()
                    .map(|f| (f.features().to_string(), start, end))
            })
            .collect();
        (label.text().to_string(), features, label)
    }

    /// Every label under `root`, `root` included.
    fn all_labels(root: &gtk4::Widget) -> Vec<gtk4::Label> {
        let mut found: Vec<gtk4::Label> = root
            .downcast_ref::<gtk4::Label>()
            .cloned()
            .into_iter()
            .collect();
        let mut child = root.first_child();
        while let Some(c) = child {
            found.extend(all_labels(&c));
            child = c.next_sibling();
        }
        found
    }

    /// The first widget of type `T` under `root`, `root` included.
    fn find_widget<T: IsA<gtk4::Widget>>(root: &gtk4::Widget) -> Option<T> {
        if let Some(found) = root.downcast_ref::<T>() {
            return Some(found.clone());
        }
        let mut child = root.first_child();
        while let Some(c) = child {
            if let Some(found) = find_widget(&c) {
                return Some(found);
            }
            child = c.next_sibling();
        }
        None
    }

    /// Every `T` under `root`, depth first, in order.
    fn all_of<T: IsA<gtk4::Widget>>(root: &gtk4::Widget) -> Vec<T> {
        let mut found: Vec<T> = root.downcast_ref::<T>().cloned().into_iter().collect();
        let mut child = root.first_child();
        while let Some(c) = child {
            found.extend(all_of::<T>(&c));
            child = c.next_sibling();
        }
        found
    }

    /// The expander's rows, switches and drop-downs, in order.
    fn feature_rows_of(expander: &adw::ExpanderRow) -> Vec<adw::PreferencesRow> {
        all_of::<adw::PreferencesRow>(expander.upcast_ref())
            .into_iter()
            .filter(|r| r.is::<adw::SwitchRow>() || r.is::<adw::ComboRow>())
            .collect()
    }

    /// Serves [`listed`] for Fira Code and nothing for any other family, and
    /// records every family it is asked for.
    fn fake_lister(asked: Rc<RefCell<Vec<String>>>) -> FeatureLister {
        Rc::new(move |_: &gtk4::Widget, family: &str| {
            asked.borrow_mut().push(family.to_string());
            if family == "Fira Code" {
                listed()
            } else {
                Vec::new()
            }
        })
    }

    /// Lists with the real font code, as the editor does.
    fn real_lister() -> FeatureLister {
        Rc::new(|widget: &gtk4::Widget, family: &str| {
            tililix_render::font::features::available_features(&widget.pango_context(), family)
        })
    }

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh font_group_lists_the_font_features"]
    fn font_group_lists_the_font_features() {
        crate::test_display::init_test_display_with_test_fonts();
        libadwaita::init().expect("adw init");
        let mut config = three_profiles();
        let work = config.profiles.get_mut("work").expect("work");
        work.font_family = "Fira Code".to_string();
        work.font_features.insert(tag("ss01"), true);
        work.font_features.insert(tag("cv04"), true);
        let draft = DraftState::new(config);
        let name = Rc::new(RefCell::new("work".to_string()));
        let profile = draft.config.borrow().profiles["work"].clone();
        let asked = Rc::new(RefCell::new(Vec::new()));
        let mono = FontChoice {
            family: "Fira Mono".into(),
            weight: None,
            bold_weight: None,
        };
        let group = build_font_group(
            &profile,
            &name,
            &draft,
            &Rc::default(),
            fake_lister(Rc::clone(&asked)),
            fake_chooser(vec![Some(mono)], Rc::default()),
        );
        let stored = || draft.config.borrow().profiles["work"].font_features.clone();

        assert_eq!(*asked.borrow(), ["Fira Code"]);
        let expander = row_titled::<adw::ExpanderRow>(&group, "Font Features");
        assert!(expander.is_sensitive());
        assert!(!expander.is_expanded(), "collapsed");
        let titles: Vec<String> = feature_rows_of(&expander)
            .iter()
            .map(|r| r.title().to_string())
            .collect();
        assert_eq!(
            titles,
            ["0", "a", "i", "r"],
            "one row per character, digits first; calt is the Ligatures switch's"
        );
        assert!(
            feature_rows_of(&expander).iter().all(|r| !r.uses_markup()),
            "font names are plain text"
        );

        let i = row_titled::<adw::ComboRow>(&group, "i");
        assert_eq!(i.subtitle().as_deref(), Some("Letter"));
        assert_eq!(i.tooltip_text().as_deref(), Some("cv03, cv04"));
        let model = i.model().expect("a model");
        let names: Vec<String> = (0..model.n_items())
            .filter_map(|n| model.item(n).and_downcast::<gtk4::StringObject>())
            .map(|s| s.string().to_string())
            .collect();
        assert_eq!(
            names,
            ["Default", "Character Variant 3", "Character Variant 4"]
        );
        assert_eq!(i.selected(), 2, "the stored cv04");

        let a = row_titled::<adw::SwitchRow>(&group, "a");
        assert!(!a.is_active(), "the font's default");
        assert_eq!(
            a.subtitle().as_deref(),
            Some("Letter \u{b7} Character Variant 1")
        );
        assert_eq!(
            a.tooltip_text().as_deref(),
            Some("cv01"),
            "the tag is the tooltip"
        );
        let (text, features, label) = preview_of(&a);
        assert_eq!(text, "a \u{2192} a", "the character without, then with");
        assert_eq!(
            features,
            [
                ("cv01 0".to_string(), 0, 1),
                (
                    "cv01 1".to_string(),
                    u32::try_from(1 + PREVIEW_ARROW.len()).expect("small"),
                    gtk4::pango::ATTR_INDEX_TO_TEXT_END
                ),
            ]
        );
        assert!(!label.uses_markup(), "plain text");
        let attrs = label.attributes().expect("attributes").attributes();
        let family = attrs.iter().find_map(|a| {
            a.downcast_ref::<gtk4::pango::AttrString>()
                .map(|s| s.value().to_string())
        });
        assert_eq!(
            family.as_deref(),
            Some("Fira Code"),
            "in the profile's font"
        );
        let scale = attrs.iter().find_map(|a| {
            a.downcast_ref::<gtk4::pango::AttrFloat>()
                .filter(|f| f.type_() == gtk4::pango::AttrType::Scale)
                .map(|f| f.value())
        });
        assert_eq!(scale, Some(1.2), "slightly larger than the row's text");
        let switch = find_widget::<gtk4::Switch>(a.upcast_ref()).expect("the switch");
        assert!(
            std::iter::successors(label.next_sibling(), |w| w.next_sibling())
                .any(|w| w == switch.clone().upcast::<gtk4::Widget>()),
            "the preview sits before the switch"
        );
        assert!(
            row_titled::<adw::SwitchRow>(&group, "r").is_active(),
            "stored"
        );
        assert!(!draft.dirty.get(), "building the group edits nothing");

        i.set_selected(1);
        assert!(draft.dirty.get(), "an edit enables Apply");
        assert_eq!(
            stored(),
            [(tag("cv03"), true), (tag("ss01"), true)].into(),
            "one alternative of i at a time"
        );
        i.set_selected(0);
        a.set_active(true);
        assert_eq!(
            stored(),
            [(tag("cv01"), true), (tag("ss01"), true)].into(),
            "Default stores nothing"
        );

        row_titled::<adw::ActionRow>(&group, "Font").emit_by_name::<()>("activated", &[]);
        assert_eq!(
            *asked.borrow(),
            ["Fira Code", "Fira Mono"],
            "listed again for the new family"
        );
        assert!(
            feature_rows_of(&expander).is_empty(),
            "the old rows are gone"
        );
        assert!(!expander.is_sensitive(), "nothing to switch in this font");
        assert_eq!(
            expander.subtitle().as_str(),
            "This font has no optional features."
        );
        assert_eq!(
            stored(),
            [(tag("cv01"), true), (tag("ss01"), true)].into(),
            "a switch the new font lacks is kept"
        );
        assert_eq!(
            draft.config.borrow().profiles["home"].font_features,
            Default::default(),
            "other profiles are untouched"
        );
    }

    /// Glyph ids of `label`'s text before and after the preview arrow (all of
    /// it when there is none), as the label itself shapes them, and the
    /// families of the fonts it shapes them with.
    fn shaped_halves(label: &gtk4::Label) -> (Vec<u32>, Vec<u32>, Vec<String>) {
        let text = label.text();
        let (arrow, after) = text
            .find(PREVIEW_ARROW)
            .map_or((text.len(), text.len()), |a| (a, a + PREVIEW_ARROW.len()));
        let (mut before, mut with, mut families) = (Vec::new(), Vec::new(), Vec::new());
        for line in label.layout().lines_readonly() {
            for run in line.runs() {
                let item = run.item();
                let offset = usize::try_from(item.offset()).expect("offset");
                let font = item.analysis().font().describe();
                families.push(font.family().map(|f| f.to_string()).unwrap_or_default());
                let glyphs = run.glyph_string();
                for (info, &cluster) in glyphs.glyph_info().iter().zip(glyphs.log_clusters()) {
                    let byte = offset + usize::try_from(cluster).expect("cluster");
                    if byte < arrow {
                        before.push(info.glyph());
                    } else if byte >= after {
                        with.push(info.glyph());
                    }
                }
            }
        }
        (before, with, families)
    }

    /// With the bundled fonts and the real lister, every row's preview
    /// changes in the label's own font: a switch's two halves differ, and a
    /// drop-down's entries all differ from each other. A family stored with
    /// a style word previews its family.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh font_group_previews_differ"]
    fn font_group_previews_differ_in_the_label_s_own_font() {
        crate::test_display::init_test_display_with_test_fonts();
        libadwaita::init().expect("adw init");
        let fira = [
            "0",
            "3",
            "Old-style figures",
            "a",
            "g",
            "i",
            "l",
            "r",
            "*",
            "~",
            "%",
            "|",
            "&",
            "$",
            "@",
            "\\",
            "<=",
            "=<",
            ">=",
            "/=",
            ".-",
            ":-",
            "[]",
            ".=",
            "Character variant 28",
            "Character variant 29",
            "Character variant 31",
            "Stylistic set 2",
            "Stylistic set 7",
            "Stylistic set 8",
            "Stylistic set 9",
        ];
        for (family, resolved, expected) in [
            ("Cascadia Code", "Cascadia Code", &["0"][..]),
            ("Fira Code", "Fira Code", &fira[..]),
            ("Fira Code Book", "Fira Code", &fira[..]),
        ] {
            let mut config = three_profiles();
            config.profiles.get_mut("work").expect("work").font_family = family.into();
            let draft = DraftState::new(config);
            let name = Rc::new(RefCell::new("work".to_string()));
            let profile = draft.config.borrow().profiles["work"].clone();
            let group = build_font_group(
                &profile,
                &name,
                &draft,
                &Rc::default(),
                real_lister(),
                no_chooser(),
            );
            let window = gtk4::Window::new();
            window.set_child(Some(&group));
            window.present();
            wait_mapped(&window);
            let expander = row_titled::<adw::ExpanderRow>(&group, "Font Features");
            expander.set_expanded(true);
            settle();
            let rows = feature_rows_of(&expander);
            let titles: Vec<String> = rows.iter().map(|r| r.title().to_string()).collect();
            assert_eq!(titles, expected, "{family}");
            for row in &rows {
                let tip = row.tooltip_text();
                if let Some(combo) = row.downcast_ref::<adw::ComboRow>() {
                    let model = combo.model().expect("a model");
                    let mut seen: Vec<Vec<u32>> = Vec::new();
                    for n in 0..model.n_items() {
                        combo.set_selected(n);
                        settle();
                        let (_, _, label) = preview_of(combo);
                        let (glyphs, _, families) = shaped_halves(&label);
                        assert_eq!(label.text(), combo.title(), "{family} {tip:?}");
                        assert!(families.iter().all(|f| f == resolved), "{families:?}");
                        assert!(
                            !seen.contains(&glyphs),
                            "{family} {tip:?}: entry {n} draws like another"
                        );
                        seen.push(glyphs);
                    }
                } else {
                    let (_, _, label) = preview_of(row);
                    let (before, with, families) = shaped_halves(&label);
                    assert!(
                        families.iter().all(|f| f == resolved),
                        "{family} {tip:?}: shaped with {families:?}"
                    );
                    assert!(!before.is_empty(), "{family}: empty preview");
                    assert_ne!(
                        before,
                        with,
                        "{family} {tip:?}: {:?} looks the same with the feature on",
                        label.text()
                    );
                }
            }
            window.destroy();
        }
    }

    /// A feature whose preview shapes to the same glyphs with and without it
    /// tells the user nothing: it is not shown.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh font_group_hides_previews_that_change_nothing"]
    fn font_group_hides_previews_that_change_nothing() {
        crate::test_display::init_test_display_with_test_fonts();
        libadwaita::init().expect("adw init");
        let lister: FeatureLister = Rc::new(|_: &gtk4::Widget, family: &str| {
            let mut list = listed();
            // Fira Code's ss02 restyles <= and >=, not the letter x.
            list.push(info(b"ss02", "Stylistic Set 2", &["x"]));
            // Its cv05 restyles i, but not the letter j.
            list.push(info(b"cv05", "Character Variant 5", &["i", "j"]));
            if family == "Fira Code" {
                list
            } else {
                Vec::new()
            }
        });
        let mut config = three_profiles();
        config.profiles.get_mut("work").expect("work").font_family = "Fira Code".into();
        let draft = DraftState::new(config);
        let name = Rc::new(RefCell::new("work".to_string()));
        let profile = draft.config.borrow().profiles["work"].clone();
        let group = build_font_group(
            &profile,
            &name,
            &draft,
            &Rc::default(),
            lister,
            no_chooser(),
        );
        assert!(find_row(&group, "x").is_none(), "nothing to see");
        let titles: Vec<String> = feature_rows_of(&row_titled(&group, "Font Features"))
            .iter()
            .map(|r| r.title().to_string())
            .collect();
        assert_eq!(titles, ["0", "a", "i", "r", "Character Variant 5"]);
    }

    /// `count` stored switches the [`listed`] font lacks.
    fn hidden_switches(count: usize) -> std::collections::BTreeMap<FeatureTag, bool> {
        (2..=20)
            .map(|n| format!("ss{n:02}"))
            .chain((5..=99).map(|n| format!("cv{n:02}")))
            .take(count)
            .map(|t| (tag(&t), true))
            .collect()
    }

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh font_group_stops_at_the_switch_cap"]
    fn font_group_stops_at_the_switch_cap() {
        crate::test_display::init_test_display_with_test_fonts();
        libadwaita::init().expect("adw init");
        let mut config = three_profiles();
        let work = config.profiles.get_mut("work").expect("work");
        work.font_family = "Fira Code".to_string();
        work.font_features = hidden_switches(tililix_core::profile::MAX_FONT_FEATURES - 1);
        let draft = DraftState::new(config);
        let name = Rc::new(RefCell::new("work".to_string()));
        let profile = draft.config.borrow().profiles["work"].clone();
        let group = build_font_group(
            &profile,
            &name,
            &draft,
            &Rc::default(),
            fake_lister(Rc::default()),
            no_chooser(),
        );
        let row = |title| find_row(&group, title).expect("a row");
        let titles = ["0", "a", "i", "r"];
        assert!(
            titles.iter().all(|t| row(t).is_sensitive()),
            "below the cap"
        );

        row_titled::<adw::SwitchRow>(&group, "0").set_active(true);
        for title in ["a", "i", "r"] {
            assert!(!row(title).is_sensitive(), "{title} at the cap");
        }
        assert!(row("0").is_sensitive(), "a stored switch can go back");

        row_titled::<adw::SwitchRow>(&group, "0").set_active(false);
        assert!(
            titles.iter().all(|t| row(t).is_sensitive()),
            "below the cap again"
        );
        assert_eq!(
            draft.config.borrow().profiles["work"].font_features.len(),
            tililix_core::profile::MAX_FONT_FEATURES - 1
        );
    }

    /// End to end with a bundled font: the profile editor's "Font Features"
    /// expander lists Fira Code's own switches, and turning ligatures off
    /// there reaches the pane's frame with another interned feature list.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh the_profile_editor_lists_the_font_s_features"]
    fn the_profile_editor_lists_the_font_s_features_and_ligatures_off_reach_the_frame() {
        /// Every descendant of `root` that is a `T`, depth first.
        fn descendants<T: IsA<gtk4::Widget>>(root: &gtk4::Widget) -> Vec<T> {
            let mut found = Vec::new();
            let mut stack = vec![root.clone()];
            while let Some(widget) = stack.pop() {
                if let Some(hit) = widget.downcast_ref::<T>() {
                    found.push(hit.clone());
                }
                let mut child = widget.first_child();
                while let Some(c) = child {
                    child = c.next_sibling();
                    stack.push(c);
                }
            }
            found
        }

        crate::test_display::init_test_display_with_test_fonts();
        libadwaita::init().expect("adw init");
        // Apply saves under XDG_CONFIG_HOME: keep it off the developer's file.
        let home =
            std::env::temp_dir().join(format!("tililix-e2e-features-{}", std::process::id()));
        std::fs::create_dir_all(&home).expect("scratch config home");
        std::env::set_var("XDG_CONFIG_HOME", &home);
        assert!(crate::config_watcher::config_path().starts_with(&home));

        let app = crate::application::Application::default();
        let mut config = tililix_core::Config::default();
        // `Config::default()` holds no profile: insert the default one.
        let name = config.default_profile.clone();
        config.profiles.insert(
            name.clone(),
            tililix_core::Profile {
                font_family: "Fira Code".into(),
                ligatures: true,
                ..tililix_core::Profile::default()
            },
        );
        app.set_config_for_test(config);
        crate::cli_ops::open_window(&app, None);
        wait_for("the window", || !app.known_windows().is_empty());
        settle();
        let (wid, tid, pane) = {
            let ws = app.workspace();
            let ws = ws.borrow();
            let window = &ws.windows()[0];
            let tid = window.tabs[0];
            (window.id, tid, ws.tab(tid).expect("tab").layout.focused())
        };
        let term = app
            .tab_widget(tid)
            .expect("tab widget")
            .terminal_for(pane)
            .expect("terminal");
        wait_for("a first frame", || term.last_frame_params().is_some());
        let before = term.last_frame_params().expect("a frame");
        assert!(before.ligatures, "ligatures are on by default");

        let window = app.window_widget(wid).expect("the window");
        let draft = DraftState::new(app.config());
        let dialog = open_preferences(&window, &draft, Some(&name));
        let nav = find_nav(dialog.upcast_ref()).expect("the navigation view");
        let page = nav.visible_page().expect("the editor page");
        let root: &gtk4::Widget = page.upcast_ref();

        let expander = descendants::<adw::ExpanderRow>(root)
            .into_iter()
            .find(|row| row.title() == "Font Features")
            .expect("the font features expander");
        assert!(expander.is_sensitive(), "Fira Code has optional features");
        let tags: Vec<String> = feature_rows_of(&expander)
            .iter()
            .filter_map(|row| row.tooltip_text())
            .flat_map(|s| s.split(", ").map(str::to_owned).collect::<Vec<_>>())
            .collect();
        for tag in ["ss01", "cv01", "zero", "onum"] {
            assert!(tags.iter().any(|s| s == tag), "no `{tag}` row in {tags:?}");
        }
        for tag in ["frac", "sups", "case", "tnum", "pnum"] {
            assert!(!tags.iter().any(|s| s == tag), "`{tag}` offered: {tags:?}");
        }
        let zero = descendants::<adw::ComboRow>(expander.upcast_ref())
            .into_iter()
            .find(|row| row.title() == "0")
            .expect("the 0 row");
        let model = zero.model().expect("a model");
        let slashed = (0..model.n_items())
            .find(|&n| {
                model
                    .item(n)
                    .and_downcast::<gtk4::StringObject>()
                    .is_some_and(|s| s.string() == "Slashed zero")
            })
            .expect("the slashed zero entry");
        zero.set_selected(slashed);

        let ligatures = descendants::<adw::SwitchRow>(root)
            .into_iter()
            .find(|row| row.title() == "Ligatures")
            .expect("the ligature switch");
        ligatures.set_active(false);
        let apply = draft.apply_buttons.borrow()[0].clone();
        assert!(apply.is_sensitive(), "the edits are pending");
        apply.emit_clicked();

        // The write is debounced by 500 ms.
        wait_for("the font features on disk", || {
            std::fs::read_to_string(crate::config_watcher::config_path())
                .is_ok_and(|text| text.contains("zero = true"))
        });
        wait_for("the new frame", || {
            term.last_frame_params()
                .is_some_and(|f| !f.ligatures && f.feature_set != before.feature_set)
        });
        let saved = std::fs::read_to_string(crate::config_watcher::config_path())
            .expect("the saved config");
        assert!(saved.contains("zero = true"), "{saved}");
        let after = term.last_frame_params().expect("a frame");
        assert!(!after.ligatures, "ligatures off reaches the frame");
        assert_ne!(
            after.feature_set, before.feature_set,
            "another feature list"
        );
        dialog.force_close();
        let _ = std::fs::remove_dir_all(&home);
    }

    use tililix_render::font::catalog::{CatalogEntry, WeightItem, WeightLabel};

    /// A monospace catalogue entry shown as `name`, storing `family`, with upright faces
    /// `weights` (weight, style name).
    fn catalog_entry(name: &str, family: &str, weights: &[(u16, &str)]) -> CatalogEntry {
        CatalogEntry {
            name: name.to_string(),
            family: family.to_string(),
            members: vec![family.to_string()],
            weights: weights
                .iter()
                .map(|&(weight, label)| WeightItem {
                    weight,
                    label: WeightLabel::Text(label.to_string()),
                    family: None,
                })
                .collect(),
            monospace: true,
            nerd: false,
            nerd_v2: false,
            variable: false,
            draws_own_name: true,
        }
    }

    /// A default profile on `family` with normal weight `weight`.
    fn on_font(family: &str, weight: Option<u16>) -> tililix_core::Profile {
        tililix_core::Profile {
            font_family: family.to_string(),
            font_weight: weight,
            ..tililix_core::Profile::default()
        }
    }

    #[test]
    fn font_subtitle_names_a_listed_font_and_its_weight() {
        let family = "CaskaydiaCove Nerd Font Mono";
        let caskaydia = catalog_entry(
            "CaskaydiaCove",
            family,
            &[(350, "SemiLight"), (400, "Regular"), (700, "Bold")],
        );
        let listed = FontStatus::Listed(&caskaydia);
        assert_eq!(
            font_subtitle(&on_font(family, None), listed),
            "CaskaydiaCove",
            "an implicit 400 says nothing"
        );
        assert_eq!(
            font_subtitle(&on_font(family, Some(400)), listed),
            "CaskaydiaCove \u{b7} Regular",
            "an explicit 400 is named"
        );
        assert_eq!(
            font_subtitle(&on_font(family, Some(350)), listed),
            "CaskaydiaCove \u{b7} SemiLight"
        );
        assert_eq!(
            font_subtitle(&on_font(family, Some(550)), listed),
            "CaskaydiaCove \u{b7} 550",
            "no face has that weight"
        );
    }

    #[test]
    fn font_subtitle_reads_a_style_word_when_no_weight_is_stored() {
        let fira = catalog_entry("Fira Code", "Fira Code", &[(400, "Regular"), (700, "Bold")]);
        assert_eq!(
            font_subtitle(
                &on_font("Fira Code Medium", None),
                FontStatus::Listed(&fira)
            ),
            "Fira Code \u{b7} 500"
        );
        assert_eq!(
            font_subtitle(
                &on_font("Fira Code Medium", Some(700)),
                FontStatus::Listed(&fira)
            ),
            "Fira Code \u{b7} Bold",
            "a stored weight wins over the style word"
        );
    }

    #[test]
    fn font_subtitle_names_the_system_font_and_missing_families() {
        let system = FontStatus::System {
            resolved: "DejaVu Sans Mono",
        };
        assert_eq!(
            font_subtitle(&on_font("monospace", None), system),
            "System monospace font (DejaVu Sans Mono)"
        );
        assert_eq!(
            font_subtitle(&on_font("monospace", Some(700)), system),
            "System monospace font (DejaVu Sans Mono) \u{b7} Bold",
            "generic weights are named by the weight words"
        );
        assert_eq!(
            font_subtitle(&on_font("monospace", Some(550)), system),
            "System monospace font (DejaVu Sans Mono) \u{b7} 550"
        );
        let missing = FontStatus::Missing {
            resolved: "DejaVu Sans Mono",
        };
        assert_eq!(
            font_subtitle(&on_font("Gone Mono", None), missing),
            "Gone Mono \u{2014} not installed, using DejaVu Sans Mono"
        );
    }

    /// Hostile text: a stored family and a resolved name carrying a bidi override, a
    /// zero-width space, an escape sequence and markup.
    #[test]
    fn font_subtitle_drops_control_and_format_characters() {
        let missing = FontStatus::Missing {
            resolved: "Evil\u{1b}[31m Mono",
        };
        assert_eq!(
            font_subtitle(&on_font("A & <b>B</b>\u{202e}\u{200b}", None), missing),
            "A & <b>B</b> \u{2014} not installed, using Evil[31m Mono",
            "markup stays text; the row shows it without markup"
        );
    }

    /// The subtitle cleans the font names in it, not the translated text around them: a
    /// translated weight name keeps its ZWNJ and RLM (the msgid stands in for the translation).
    #[test]
    fn font_subtitle_keeps_a_translated_weight_name_intact() {
        let named = tililix_i18n::Msg {
            ctxt: "font-weight",
            id: "\u{646}\u{6CC}\u{645}\u{200C}\u{636}\u{62E}\u{6CC}\u{645}\u{200F}\u{61C}",
        };
        let mut entry = catalog_entry("Fira\u{202E} Code", "Fira Code", &[(400, "Regular")]);
        entry.weights.push(WeightItem {
            weight: 450,
            label: WeightLabel::Named(named),
            family: None,
        });
        assert_eq!(
            font_subtitle(&on_font("Fira Code", Some(450)), FontStatus::Listed(&entry)),
            format!("Fira Code \u{b7} {}", named.id)
        );
    }

    /// Every opening of a fake chooser: the draft profile's family and the scheme's name.
    type Opened = Rc<RefCell<Vec<(String, String)>>>;

    /// A chooser that records each opening in `opened` and answers it at once with the next
    /// of `answers`. `None`, or no answer left, is a Cancel.
    fn fake_chooser(answers: Vec<Option<FontChoice>>, opened: Opened) -> FontChooser {
        let answers = RefCell::new(std::collections::VecDeque::from(answers));
        Rc::new(
            move |_parent: &gtk4::Widget,
                  profile: &tililix_core::Profile,
                  scheme: &tililix_core::ColorScheme,
                  done: Box<dyn FnOnce(FontChoice)>| {
                opened
                    .borrow_mut()
                    .push((profile.font_family.clone(), scheme.name.clone()));
                let answer = answers.borrow_mut().pop_front().flatten();
                if let Some(choice) = answer {
                    done(choice);
                }
            },
        )
    }

    /// A chooser whose every opening is a Cancel.
    fn no_chooser() -> FontChooser {
        fake_chooser(Vec::new(), Rc::default())
    }

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh font_group_font_row_stores_the_chosen_font"]
    fn font_group_font_row_stores_the_chosen_font() {
        crate::test_display::init_test_display_with_test_fonts();
        libadwaita::init().expect("adw init");
        let mut config = three_profiles();
        config.profiles.get_mut("work").expect("work").font_family = "Fira Code".into();
        let draft = DraftState::new(config);
        let name = Rc::new(RefCell::new("work".to_string()));
        let profile = draft.config.borrow().profiles["work"].clone();
        let asked = Rc::new(RefCell::new(Vec::new()));
        let opened: Opened = Rc::default();
        let mono = FontChoice {
            family: "Fira Mono".into(),
            weight: Some(350),
            bold_weight: Some(800),
        };
        let group = build_font_group(
            &profile,
            &name,
            &draft,
            &Rc::new(crate::theme_folder::bundled_library()),
            fake_lister(Rc::clone(&asked)),
            fake_chooser(vec![None, Some(mono)], Rc::clone(&opened)),
        );
        let font = row_titled::<adw::ActionRow>(&group, "Font");
        assert!(font.is_activatable(), "the row opens the chooser");
        assert!(!font.uses_markup(), "font names are plain text");
        draft
            .config
            .borrow_mut()
            .profiles
            .get_mut("work")
            .expect("work")
            .color_scheme = "catppuccin-mocha".into();
        let mocha = "catppuccin-mocha".to_string();

        font.emit_by_name::<()>("activated", &[]);
        assert_eq!(
            *opened.borrow(),
            [("Fira Code".to_string(), mocha.clone())],
            "opened on the draft profile, with its scheme"
        );
        assert!(!draft.dirty.get(), "Cancel writes nothing");
        assert_eq!(*asked.borrow(), ["Fira Code"]);

        font.emit_by_name::<()>("activated", &[]);
        let work = draft.config.borrow().profiles["work"].clone();
        assert_eq!(
            (
                work.font_family.as_str(),
                work.font_weight,
                work.font_bold_weight
            ),
            ("Fira Mono", Some(350), Some(800)),
            "one edit stores the family and both weights"
        );
        assert!(draft.dirty.get(), "an edit enables Apply");
        assert_eq!(
            *asked.borrow(),
            ["Fira Code", "Fira Mono"],
            "features listed again for the new family"
        );
        assert_eq!(
            draft.config.borrow().profiles["home"],
            tililix_core::Profile::default(),
            "other profiles are untouched"
        );
    }

    /// The bundled test fonts' families: what fontconfig can substitute under them.
    const BUNDLED_FAMILIES: [&str; 4] = [
        "Cascadia Code",
        "Fira Code",
        "Fira Mono",
        "Noto Color Emoji",
    ];

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh font_group_font_row_subtitles_name_the_font"]
    fn font_group_font_row_subtitles_name_the_font() {
        crate::test_display::init_test_display_with_test_fonts();
        libadwaita::init().expect("adw init");
        let subtitle_for = |family: &str, weight: Option<u16>| -> String {
            let mut config = three_profiles();
            let work = config.profiles.get_mut("work").expect("work");
            work.font_family = family.into();
            work.font_weight = weight;
            let draft = DraftState::new(config);
            let name = Rc::new(RefCell::new("work".to_string()));
            let profile = draft.config.borrow().profiles["work"].clone();
            let group = build_font_group(
                &profile,
                &name,
                &draft,
                &Rc::default(),
                fake_lister(Rc::default()),
                no_chooser(),
            );
            let row = row_titled::<adw::ActionRow>(&group, "Font");
            assert!(!row.uses_markup(), "font names are plain text");
            row.subtitle().map(|s| s.to_string()).unwrap_or_default()
        };
        assert_eq!(subtitle_for("Fira Code", None), "Fira Code");
        assert_eq!(
            subtitle_for("Fira Code", Some(700)),
            "Fira Code \u{b7} Bold"
        );
        assert_eq!(subtitle_for("Fira Code", Some(550)), "Fira Code \u{b7} 550");

        let system = subtitle_for("monospace", None);
        let picked = system
            .strip_prefix("System monospace font (")
            .and_then(|s| s.strip_suffix(')'))
            .unwrap_or_else(|| panic!("{system:?}"));
        assert!(BUNDLED_FAMILIES.contains(&picked), "{system:?}");

        let missing = subtitle_for("No Such Font", None);
        let used = missing
            .strip_prefix("No Such Font \u{2014} not installed, using ")
            .unwrap_or_else(|| panic!("{missing:?}"));
        assert!(BUNDLED_FAMILIES.contains(&used), "{missing:?}");

        let hostile = subtitle_for("A & <b>B</b>\u{202e}", None);
        assert!(
            hostile.starts_with("A & <b>B</b> \u{2014} not installed, using "),
            "{hostile:?}"
        );

        // A choice updates the subtitle at once.
        let mut config = three_profiles();
        config.profiles.get_mut("work").expect("work").font_family = "Fira Code".into();
        let draft = DraftState::new(config);
        let name = Rc::new(RefCell::new("work".to_string()));
        let profile = draft.config.borrow().profiles["work"].clone();
        let bold_mono = FontChoice {
            family: "Fira Mono".into(),
            weight: Some(700),
            bold_weight: Some(700),
        };
        let group = build_font_group(
            &profile,
            &name,
            &draft,
            &Rc::default(),
            fake_lister(Rc::default()),
            fake_chooser(vec![Some(bold_mono)], Rc::default()),
        );
        let row = row_titled::<adw::ActionRow>(&group, "Font");
        row.emit_by_name::<()>("activated", &[]);
        assert_eq!(row.subtitle().as_deref(), Some("Fira Mono \u{b7} Bold"));
    }

    /// The Font row follows a catalogue rebuilt after a Fontconfig change: a family missing
    /// when the row was built is named as installed once its fonts are added.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh font_group_font_row_follows_a_catalogue_rebuild"]
    fn font_group_font_row_follows_a_catalogue_rebuild() {
        use crate::application::fontconfig_test_support as fontconfig;
        use crate::presenter::test_support::pump_until;
        let root = fontconfig::start_with_mono_only();
        libadwaita::init().expect("adw init");
        let settings = gtk4::Settings::default().expect("GTK is initialised");
        fontconfig::watch(&settings);
        let mut config = three_profiles();
        config.profiles.get_mut("work").expect("work").font_family = "Fira Code".into();
        let draft = DraftState::new(config);
        let name = Rc::new(RefCell::new("work".to_string()));
        let profile = draft.config.borrow().profiles["work"].clone();
        let group = build_font_group(
            &profile,
            &name,
            &draft,
            &Rc::default(),
            fake_lister(Rc::default()),
            no_chooser(),
        );
        let window = gtk4::Window::new();
        window.set_child(Some(&group));
        window.present();
        let row = row_titled::<adw::ActionRow>(&group, "Font");
        let subtitle = || row.subtitle().map(|s| s.to_string()).unwrap_or_default();
        let before = subtitle();

        fontconfig::write_conf(&root, true);
        fontconfig::bump_twice(&settings);
        let followed = pump_until(std::time::Duration::from_secs(5), || {
            subtitle() == "Fira Code"
        });
        let after = subtitle();
        window.destroy();
        let _ = std::fs::remove_dir_all(&root);

        assert_eq!(
            before, "Fira Code \u{2014} not installed, using Fira Mono",
            "precondition: only Fira Mono is configured"
        );
        assert!(followed, "the Font row still reads {after:?}");
    }

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh font_group_keeps_features_the_family_lacks"]
    fn font_group_keeps_features_the_family_lacks() {
        crate::test_display::init_test_display_with_test_fonts();
        libadwaita::init().expect("adw init");
        let mut config = three_profiles();
        let work = config.profiles.get_mut("work").expect("work");
        work.font_family = "Fira Code".into();
        work.font_features.insert(tag("cv01"), true);
        // Not among the features `listed` serves: hidden from the start.
        work.font_features.insert(tag("ss05"), true);
        let draft = DraftState::new(config);
        let name = Rc::new(RefCell::new("work".to_string()));
        let profile = draft.config.borrow().profiles["work"].clone();
        let to = |family: &str| FontChoice {
            family: family.into(),
            weight: None,
            bold_weight: None,
        };
        let group = build_font_group(
            &profile,
            &name,
            &draft,
            &Rc::default(),
            fake_lister(Rc::default()),
            fake_chooser(
                vec![Some(to("Fira Mono")), Some(to("Fira Code"))],
                Rc::default(),
            ),
        );
        let stored = || draft.config.borrow().profiles["work"].font_features.clone();
        let titles = || -> Vec<String> {
            feature_rows_of(&row_titled(&group, "Font Features"))
                .iter()
                .map(|r| r.title().to_string())
                .collect()
        };
        let font = row_titled::<adw::ActionRow>(&group, "Font");
        assert_eq!(titles(), ["0", "a", "i", "r"], "ss05 has no row");

        font.emit_by_name::<()>("activated", &[]);
        assert!(titles().is_empty(), "Fira Mono offers none of them");
        assert_eq!(
            stored(),
            [(tag("cv01"), true), (tag("ss05"), true)].into(),
            "kept while hidden"
        );

        font.emit_by_name::<()>("activated", &[]);
        assert!(
            row_titled::<adw::SwitchRow>(&group, "a").is_active(),
            "shown again with a family that has it"
        );
        row_titled::<adw::SwitchRow>(&group, "a").set_active(false);
        assert_eq!(
            stored(),
            [(tag("ss05"), true)].into(),
            "editing a shown row keeps the hidden one"
        );
    }

    /// The Font row's catalogue subscription holds the draft; it must go with the row, or every
    /// editor opened leaks a subscriber that keeps the draft alive.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh font_group_releases_the_catalogue_subscription"]
    fn font_group_releases_the_catalogue_subscription() {
        crate::test_display::init_test_display_with_test_fonts();
        libadwaita::init().expect("adw init");
        let draft = DraftState::new(three_profiles());
        let name = Rc::new(RefCell::new("work".to_string()));
        let profile = draft.config.borrow().profiles["work"].clone();
        let before = Rc::strong_count(&draft);
        let window = gtk4::Window::new();
        window.set_child(Some(&build_font_group(
            &profile,
            &name,
            &draft,
            &Rc::default(),
            fake_lister(Rc::default()),
            no_chooser(),
        )));
        window.present();
        wait_mapped(&window);
        assert!(
            Rc::strong_count(&draft) > before,
            "the group holds the draft"
        );

        window.destroy();
        drop(window);
        wait_for("the draft to be released", || {
            Rc::strong_count(&draft) == before
        });
        assert_eq!(
            Rc::strong_count(&draft),
            before,
            "closing the group releases everything holding the draft"
        );
    }

    #[test]
    fn a_size_the_field_shows_rounded_is_not_an_edit() {
        assert!(!size_edited(10.125, 10.125));
        assert!(!size_edited(10.125, 10.12), "shown rounded down");
        assert!(!size_edited(10.125, 10.13), "shown rounded up");
        assert!(size_edited(10.125, 10.11));
        assert!(size_edited(10.125, 10.625), "the + button");
        assert!(size_edited(10.0, 10.5));
        assert!(!size_edited(10.25, 10.25));
    }

    /// A stored size finer than the step shows as is and is not rewritten without an edit.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh font_group_keeps_a_fine_stored_size"]
    fn font_group_keeps_a_fine_stored_size() {
        crate::test_display::init_test_display_with_test_fonts();
        libadwaita::init().expect("adw init");
        let mut config = three_profiles();
        config.profiles.get_mut("work").expect("work").font_size = 10.25;
        let draft = DraftState::new(config);
        let name = Rc::new(RefCell::new("work".to_string()));
        let profile = draft.config.borrow().profiles["work"].clone();
        let group = build_font_group(
            &profile,
            &name,
            &draft,
            &Rc::default(),
            fake_lister(Rc::default()),
            no_chooser(),
        );
        let window = gtk4::Window::new();
        window.set_child(Some(&group));
        window.present();
        wait_mapped(&window);
        let size = row_titled::<adw::SpinRow>(&group, "Size");
        // What GTK does when the field loses focus: re-read the shown text.
        size.update();
        settle();
        assert_eq!(size.value(), 10.25, "shown unrounded");
        assert!(!draft.dirty.get(), "no edit, no Apply");
        assert_eq!(draft.config.borrow().profiles["work"].font_size, 10.25);

        size.set_value(10.5);
        assert_eq!(draft.config.borrow().profiles["work"].font_size, 10.5);
        assert!(draft.dirty.get(), "a real edit enables Apply");
        window.destroy();
    }

    /// A stored size finer than the shown decimals comes back rounded from GTK's re-read of
    /// the field; that is not an edit.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh font_group_keeps_a_size_finer_than_shown"]
    fn font_group_keeps_a_size_finer_than_shown() {
        crate::test_display::init_test_display_with_test_fonts();
        libadwaita::init().expect("adw init");
        let mut config = three_profiles();
        config.profiles.get_mut("work").expect("work").font_size = 10.125;
        let draft = DraftState::new(config);
        let name = Rc::new(RefCell::new("work".to_string()));
        let profile = draft.config.borrow().profiles["work"].clone();
        let group = build_font_group(
            &profile,
            &name,
            &draft,
            &Rc::default(),
            fake_lister(Rc::default()),
            no_chooser(),
        );
        let window = gtk4::Window::new();
        window.set_child(Some(&group));
        window.present();
        let size = row_titled::<adw::SpinRow>(&group, "Size");
        size.update();
        assert!(
            (size.value() - 10.125).abs() < 0.006,
            "the field re-read {}",
            size.value()
        );
        assert!(!draft.dirty.get(), "no edit, no Apply");
        assert_eq!(draft.config.borrow().profiles["work"].font_size, 10.125);
        window.destroy();
    }

    /// A plan naming `labels` (kind per label) for the text tests.
    fn plan_of(
        labels: &[(tililix_core::shipped::ShippedKind, &str)],
    ) -> crate::shipped_files::RestorePlan {
        crate::shipped_files::RestorePlan {
            adds: labels
                .iter()
                .map(|&(kind, label)| crate::shipped_files::RestoreAdd {
                    kind,
                    file_name: format!("{label}.x"),
                    label: label.to_owned(),
                    replace: false,
                })
                .collect(),
        }
    }

    /// Counts per kind with their plural, at most five names then "…", labels copied as is
    /// (no placeholder expands, no markup added).
    #[test]
    fn restore_summary_counts_each_kind_and_names_five_files_at_most() {
        use tililix_core::shipped::ShippedKind::{Shader, Theme};
        assert_eq!(
            restore_summary(&plan_of(&[
                (Theme, "Dracula (new)"),
                (Theme, "Nord"),
                (Shader, "crt")
            ])),
            "Adds 2 themes and 1 shader: Dracula (new), Nord, crt"
        );
        assert_eq!(
            restore_summary(&plan_of(&[(Shader, "koi-pond-new")])),
            "Adds 1 shader: koi-pond-new"
        );
        let seven = [
            (Theme, "A"),
            (Theme, "B"),
            (Theme, "C"),
            (Theme, "D"),
            (Theme, "E"),
            (Theme, "F"),
            (Shader, "g"),
        ];
        assert_eq!(
            restore_summary(&plan_of(&seven)),
            "Adds 6 themes and 1 shader: A, B, C, D, E, …"
        );
        assert_eq!(
            restore_summary(&plan_of(&[(Theme, "<b>{names}</b> & co")])),
            "Adds 1 theme: <b>{names}</b> & co"
        );
    }

    #[test]
    fn restore_result_counts_files_and_failures() {
        assert_eq!(restore_result(0, &[]), "Nothing to restore");
        assert_eq!(restore_result(1, &[]), "Restored 1 file");
        assert_eq!(restore_result(3, &[]), "Restored 3 files");
        let errors = [
            std::io::Error::other("disk full"),
            std::io::Error::other("read-only"),
        ];
        assert_eq!(
            restore_result(0, &errors),
            "2 files could not be restored: disk full"
        );
        assert_eq!(
            restore_result(0, &errors[..1]),
            "1 file could not be restored: disk full"
        );
        assert_eq!(
            restore_result(3, &errors),
            "Restored 3 files, 2 could not be restored: disk full"
        );
        assert_eq!(
            restore_result(1, &errors[..1]),
            "Restored 1 file, 1 could not be restored: disk full"
        );
    }

    /// Points `XDG_CONFIG_HOME` at a fresh folder (each display test is its own process).
    fn files_scratch_home(name: &str) -> std::path::PathBuf {
        let home =
            std::env::temp_dir().join(format!("tililix-prefs-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(&home).expect("scratch config home");
        std::env::set_var("XDG_CONFIG_HOME", &home);
        assert!(crate::config_watcher::config_dir().starts_with(&home));
        home
    }

    /// The Themes and Shaders group in a window, as Preferences holds it: inside a toast
    /// overlay, so its toasts can be read back.
    fn files_group_in_window(open: FolderOpener) -> (adw::Window, adw::PreferencesGroup) {
        let group = build_files_group_with(open);
        let page = adw::PreferencesPage::new();
        page.add(&group);
        let overlay = adw::ToastOverlay::new();
        overlay.set_child(Some(&page));
        let window = adw::Window::new();
        window.set_default_size(640, 700);
        window.set_content(Some(&overlay));
        window.present();
        (window, group)
    }

    /// Pumps the main context until `ready` holds; fails after ten seconds (a toast waits in
    /// the overlay's queue until the one before it times out, about five seconds).
    fn files_pump_until(what: &str, ready: impl Fn() -> bool) {
        wait_for(what, ready);
    }

    /// Whether a label under `root` reads exactly `text`.
    fn files_shows_text(root: &impl IsA<gtk4::Widget>, text: &str) -> bool {
        all_labels(root.upcast_ref())
            .iter()
            .any(|label| label.label() == text)
    }

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh themes_and_shaders_rows_open_their_folders"]
    fn themes_and_shaders_rows_open_their_folders() {
        crate::test_display::init_test_display();
        libadwaita::init().expect("adw init");
        let home = files_scratch_home("folders");
        let opened: Rc<RefCell<Vec<std::path::PathBuf>>> = Rc::default();
        let fail = Rc::new(Cell::new(false));
        let open: FolderOpener = {
            let (opened, fail) = (Rc::clone(&opened), Rc::clone(&fail));
            Rc::new(move |dir: &std::path::Path| {
                opened.borrow_mut().push(dir.to_path_buf());
                if fail.get() {
                    Err("no file manager".to_owned())
                } else {
                    Ok(())
                }
            })
        };
        let (window, group) = files_group_in_window(open);
        let themes = crate::theme_folder::themes_dir();
        let shaders = crate::shader_library::library_dir();
        assert!(!themes.exists() && !shaders.exists());

        for title in ["Open Themes Folder", "Open Shaders Folder"] {
            let row = row_titled::<adw::ActionRow>(&group, title);
            assert!(!row.property::<bool>("use-markup"), "{title}");
            row.emit_by_name::<()>("activated", &[]);
        }
        assert!(themes.is_dir() && shaders.is_dir(), "created when missing");
        assert_eq!(*opened.borrow(), [themes.clone(), shaders.clone()]);

        fail.set(true);
        row_titled::<adw::ActionRow>(&group, "Open Themes Folder")
            .emit_by_name::<()>("activated", &[]);
        files_pump_until("the failure toast", || {
            files_shows_text(&window, "Could not open the folder: no file manager")
        });
        window.destroy();
        let _ = std::fs::remove_dir_all(&home);
    }

    /// Nothing to add → a toast and no question; then with a deleted theme and an edited
    /// shader: Cancel writes nothing, Restore writes the theme and the shader's side file.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh restore_row_asks_then_writes"]
    fn restore_row_asks_then_writes() {
        use tililix_core::shipped::{shipped_items, side_file_content, side_slug, ShippedKind};
        crate::test_display::init_test_display();
        libadwaita::init().expect("adw init");
        let home = files_scratch_home("restore");
        let config_dir = crate::config_watcher::config_dir();
        crate::shipped_files::run_at_launch(&config_dir);
        let (window, group) = files_group_in_window(Rc::new(|_: &std::path::Path| Ok(())));
        let restore = row_titled::<adw::ActionRow>(&group, "Restore Default Themes and Shaders");
        let alert = || find_widget::<adw::AlertDialog>(window.upcast_ref());

        restore.emit_by_name::<()>("activated", &[]);
        files_pump_until("the nothing-to-add toast", || {
            files_shows_text(&window, "Default themes and shaders are all in place")
        });
        assert!(alert().is_none(), "nothing to ask");

        let first = |kind| {
            shipped_items()
                .iter()
                .find(|item| item.kind == kind)
                .expect("a shipped item of each kind")
        };
        let (theme, shader) = (first(ShippedKind::Theme), first(ShippedKind::Shader));
        let theme_file = crate::theme_folder::themes_dir().join(format!("{}.toml", theme.slug));
        let shaders = crate::shader_library::library_dir();
        std::fs::remove_file(&theme_file).expect("delete a theme");
        std::fs::write(
            shaders.join(format!("{}.glsl", shader.slug)),
            format!("{}\n// mine\n", shader.content),
        )
        .expect("edit a shader");
        let side = shaders.join(format!("{}.glsl", side_slug(shader.slug)));

        restore.emit_by_name::<()>("activated", &[]);
        files_pump_until("the question", || alert().is_some());
        assert!(!restore.is_sensitive(), "one restore at a time");
        let question = alert().expect("the question");
        assert_eq!(
            question.property::<Option<String>>("heading").as_deref(),
            Some("Restore Default Themes and Shaders?")
        );
        assert_eq!(
            question.property::<String>("body"),
            restore_summary(&crate::shipped_files::restore_plan(&config_dir, "(new)"))
        );
        assert!(
            !question.property::<bool>("body-use-markup"),
            "names are plain text"
        );
        question.close(); // Escape answers Cancel.
        files_pump_until("Cancel", || alert().is_none() && restore.is_sensitive());
        assert!(
            !theme_file.exists() && !side.exists(),
            "Cancel writes nothing"
        );

        restore.emit_by_name::<()>("activated", &[]);
        files_pump_until("the question again", || alert().is_some());
        let question = alert().expect("the question");
        question.emit_by_name::<()>("response", &[&"restore"]);
        question.force_close();
        files_pump_until("the result toast", || {
            files_shows_text(&window, "Restored 2 files")
        });
        assert_eq!(
            std::fs::read_to_string(&theme_file).expect("theme"),
            theme.content
        );
        assert_eq!(
            std::fs::read_to_string(&side).expect("side file"),
            side_file_content(shader, "(new)")
        );
        assert!(restore.is_sensitive());
        window.destroy();
        let _ = std::fs::remove_dir_all(&home);
    }
}
