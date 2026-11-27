//! Pane attention in the GTK view: terminal events in, core deliveries out.
//!
//! `tililix_core::notify::Notifier` decides. This module reads each pane's
//! visibility from the live widgets, applies the in-app surfaces (pane
//! highlight, tab attention, toasts, beep or flash) and hands desktop
//! notifications to the installed [`DesktopSink`]. Toasts are
//! [`crate::toast`] widgets; this module decides which exist. Every
//! notification toast is built by [`show_pane_toast`]; the copy confirmation
//! ([`confirm_copy`]) is a bare, click-to-dismiss toast. Only the
//! `app.focus-pane` handler calls `present()`, and it runs on a user's click.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::time::Instant;

use gtk4::prelude::*;
use tililix_core::notify::{
    self, Delivery, EventSound, Notifier, PaneContext, PlayKind, ProgressState, RouteInputs,
    SoundChoice, ToastHost, Visibility, VisibilityInputs,
};
use tililix_core::{PaneId, WindowId};
use tililix_i18n::{gettext, gettext_noop};

use crate::application::Application;
use crate::desktop_sink::{DesktopSink, NullDesktopSink};
use crate::terminal_widget::TerminalWidget;

/// Encodes "no value" in the `progress` signal.
const NO_VALUE: i32 = -1;

/// The title of the toast confirming a copy (a msgid: translate at use).
// Translators: [toast] Copy notification › Title. Shown after a pane copies text; keep the same words as the “Confirm Copies” setting's description. Max 40 chars.
pub(crate) const COPY_TOAST_TITLE: &str = gettext_noop("Copied to clipboard");

/// The title of the toast refusing a split that would leave a terminal
/// under [`tililix_core::MIN_PANE_COLS`] x [`tililix_core::MIN_PANE_ROWS`] (a msgid:
/// translate at use).
// Translators: [toast] Refused split notification › Title. The pane is too small to be split in two. Max 40 chars.
pub(crate) const NO_ROOM_TOAST_TITLE: &str = gettext_noop("Not enough room to split");

/// The title of the toast refusing a zoom-in that would leave the pane under
/// [`tililix_core::MIN_PANE_COLS`] x [`tililix_core::MIN_PANE_ROWS`] (a msgid: translate at use).
// Translators: [toast] Refused zoom notification › Title. The pane is too small for a bigger font, so the zoom stays as it is. Max 40 chars.
pub(crate) const NO_ZOOM_ROOM_TOAST_TITLE: &str = gettext_noop("Not enough room to zoom in");

/// The attention state the application owns: the core notifier, plus what
/// the view keeps for it.
pub(crate) struct Runtime {
    notifier: RefCell<Notifier>,
    /// Per-process secret in every `app.focus-pane` target, so a target from
    /// an earlier run, or a guessed one, does nothing.
    nonce: String,
    /// Each pane's live toast, dropped when it leaves the screen. A newer
    /// toast for the pane dismisses the older wherever it is shown: one live
    /// toast per pane, app-wide.
    toasts: RefCell<HashMap<PaneId, crate::toast::ToastWidget>>,
    /// The live confirmation (a copy, or a refused split or zoom) and its pane: one
    /// app-wide, apart from `toasts`, so a confirmation and a notification
    /// never dismiss each other.
    confirmation: RefCell<Option<(PaneId, crate::toast::ToastWidget)>>,
    /// The timeout armed for the notifier's next deadline.
    timer: RefCell<Option<glib::SourceId>>,
    /// Whether a [`resync`] is already queued on idle.
    resync_queued: Cell<bool>,
    sink: RefCell<Rc<dyn DesktopSink>>,
}

impl Default for Runtime {
    /// A fresh notifier, a random nonce and the [`NullDesktopSink`].
    fn default() -> Self {
        Self {
            notifier: RefCell::new(Notifier::new()),
            nonce: uuid::Uuid::new_v4().simple().to_string(),
            toasts: RefCell::new(HashMap::new()),
            confirmation: RefCell::new(None),
            timer: RefCell::new(None),
            resync_queued: Cell::new(false),
            sink: RefCell::new(Rc::new(NullDesktopSink)),
        }
    }
}

impl Runtime {
    /// The `app.focus-pane` parameter that focuses `pane`.
    pub(crate) fn focus_target(&self, pane: PaneId) -> String {
        notify::focus_target(&self.nonce, pane)
    }

    /// Installs the backend that shows `Desktop` deliveries.
    pub(crate) fn set_desktop_sink(&self, sink: Rc<dyn DesktopSink>) {
        *self.sink.borrow_mut() = sink;
    }

    /// The installed sink, cloned out so no borrow outlives the call into it.
    fn sink(&self) -> Rc<dyn DesktopSink> {
        Rc::clone(&self.sink.borrow())
    }
}

/// Packs a progress state into the `progress` signal's `(u8, i32)`.
pub(crate) fn encode_progress(state: ProgressState) -> (u8, i32) {
    let value = |p: Option<u8>| p.map_or(NO_VALUE, i32::from);
    match state {
        ProgressState::Remove => (0, NO_VALUE),
        ProgressState::Set(p) => (1, i32::from(p)),
        ProgressState::Error(p) => (2, value(p)),
        ProgressState::Indeterminate => (3, NO_VALUE),
        ProgressState::Paused(p) => (4, value(p)),
    }
}

/// The inverse of [`encode_progress`]. Clamps percentages and rejects
/// unknown kinds.
pub(crate) fn decode_progress(kind: u8, value: i32) -> Option<ProgressState> {
    let pct = u8::try_from(value).ok().map(|p| p.min(100));
    Some(match kind {
        0 => ProgressState::Remove,
        1 => ProgressState::Set(pct?),
        2 => ProgressState::Error(pct),
        3 => ProgressState::Indeterminate,
        4 => ProgressState::Paused(pct),
        _ => return None,
    })
}

/// Connects `terminal`'s attention signals for `pane`. The caller stores
/// the ids with the pane's other handlers, so a pane moving to another tab
/// is disconnected and reconnected with them.
pub(crate) fn connect_terminal(
    terminal: &TerminalWidget,
    pane: PaneId,
) -> Vec<glib::SignalHandlerId> {
    vec![
        terminal.connect_local("bell", false, move |_| {
            if let Some(app) = default_app() {
                on_bell(&app, pane);
            }
            None
        }),
        terminal.connect_local("desktop-notification", false, move |values| {
            let title = values[1].get::<String>().unwrap_or_default();
            let body = values[2].get::<String>().unwrap_or_default();
            if let Some(app) = default_app() {
                on_desktop_notification(&app, pane, &title, &body);
            }
            None
        }),
        terminal.connect_local("progress", false, move |values| {
            let kind = values[1].get::<u8>().unwrap_or(u8::MAX);
            let value = values[2].get::<i32>().unwrap_or(NO_VALUE);
            if let (Some(app), Some(state)) = (default_app(), decode_progress(kind, value)) {
                on_progress(&app, pane, state);
            }
            None
        }),
    ]
}

/// An OSC 9/777 notification from `pane`.
pub(crate) fn on_desktop_notification(app: &Application, pane: PaneId, title: &str, body: &str) {
    let Some(ctx) = context_for(app, pane) else {
        return;
    };
    let out = app.attention().notifier.borrow_mut().on_notification(
        pane,
        &ctx,
        title,
        body,
        Instant::now(),
    );
    dispatch(app, out);
}

/// A bell from `pane`.
pub(crate) fn on_bell(app: &Application, pane: PaneId) {
    let Some(ctx) = context_for(app, pane) else {
        return;
    };
    let out = app
        .attention()
        .notifier
        .borrow_mut()
        .on_bell(pane, &ctx, Instant::now());
    dispatch(app, out);
}

/// An OSC 9;4 report from `pane`.
pub(crate) fn on_progress(app: &Application, pane: PaneId, state: ProgressState) {
    let Some(ctx) = context_for(app, pane) else {
        return;
    };
    let out = app.attention().notifier.borrow_mut().on_progress(
        pane,
        &ctx.settings,
        state,
        Instant::now(),
    );
    dispatch(app, out);
}

/// Re-evaluates every tracked pane against the view as it is now. It drops
/// closed panes, applies profile switches, clears panes that became
/// `Focused` (including through window activation), and repaints every
/// indicator, toast and selection, which therefore follow panes across tabs
/// and windows and every accent change.
pub(crate) fn resync(app: &Application) {
    if !app.is_seeded() {
        return;
    }
    let live = app.workspace().borrow().pane_ids();
    let mut out = app.attention().notifier.borrow_mut().retain(&live);
    let panes = app.attention().notifier.borrow().tracked_panes();
    let contexts: Vec<(PaneId, PaneContext)> = panes
        .into_iter()
        .filter_map(|pane| Some((pane, context_for(app, pane)?)))
        .collect();
    {
        let mut notifier = app.attention().notifier.borrow_mut();
        for (pane, ctx) in &contexts {
            out.extend(notifier.apply_settings(*pane, &ctx.settings));
            if ctx.inputs.visibility() == Visibility::Focused {
                out.extend(notifier.on_focused(*pane));
            }
        }
    }
    dispatch(app, out);
    refresh_indicators(app);
    recolor_toasts(app);
    crate::accent::refresh_selections(app);
}

/// Repaints every live pane toast, the confirmation included, in the scheme
/// of the tab its window shows now, so a tab switch (or a profile change)
/// under a toast recolours it.
fn recolor_toasts(app: &Application) {
    let runtime = app.attention();
    let toasts: Vec<_> = runtime
        .toasts
        .borrow()
        .iter()
        .map(|(pane, toast)| (*pane, toast.clone()))
        .chain(runtime.confirmation.borrow().clone())
        .collect();
    for (pane, toast) in toasts {
        if let Some(window) = toast.host_window() {
            toast.set_colors(toast_look(app, &window, pane).0);
        }
    }
}

/// Queues one [`resync`] on idle, once the view has settled. Repeated calls
/// before it runs coalesce.
pub(crate) fn resync_soon(app: &Application) {
    if app.attention().resync_queued.replace(true) {
        return;
    }
    let weak = app.downgrade();
    glib::idle_add_local_once(move || {
        if let Some(app) = weak.upgrade() {
            app.attention().resync_queued.set(false);
            resync(&app);
        }
    });
}

/// [`resync_soon`] for the default application, for widget signal handlers.
pub(crate) fn resync_default() {
    if let Some(app) = default_app() {
        resync_soon(&app);
    }
}

/// Registers `app.focus-pane` (parameter `s`, see [`focus_pane_from_target`]).
pub(crate) fn install_focus_action(app: &Application) {
    let action = gio::SimpleAction::new("focus-pane", Some(glib::VariantTy::STRING));
    let weak = app.downgrade();
    action.connect_activate(move |_, parameter| {
        let Some(app) = weak.upgrade() else {
            return;
        };
        if let Some(target) = parameter.and_then(|v| v.str()) {
            focus_pane_from_target(&app, target);
        }
    });
    app.add_action(&action);
}

/// What `app.focus-pane` does, synchronously. A stale or unknown target is a
/// no-op. Otherwise: raise the window (its `present` consumes the activation
/// token, so it must come first), select the tab, close the overview,
/// unmaximise another pane that hides this one, focus the pane, and
/// withdraw its toast and notification.
pub(crate) fn focus_pane_from_target(app: &Application, target: &str) {
    let Some(pane) = notify::parse_focus_target(target, &app.attention().nonce) else {
        log::debug!("app.focus-pane: ignored a target that is not ours");
        return;
    };
    let Some((wid, tid)) = app.workspace().borrow().locate_pane(pane) else {
        return;
    };
    let (Some(window), Some(tab)) = (app.window_widget(wid), app.tab_widget(tid)) else {
        return;
    };
    window.present();

    // Selected now as well as in the model, as `cli_ops::bring_to_front` does.
    let activated = app.workspace().borrow_mut().activate_tab(wid, tid);
    if let Ok(summary) = activated {
        crate::reconcile::apply(app, &summary);
    }
    window.select_tab_page_if_needed(&tab);
    window.close_overview();

    let maximized = app.workspace().borrow().tab(tid).and_then(|t| t.maximized);
    if maximized.is_some_and(|z| z != pane) {
        let restored = app.workspace().borrow_mut().unmaximize(tid);
        if let Ok(summary) = restored {
            crate::reconcile::apply(app, &summary);
        }
    }
    let focused = app.workspace().borrow_mut().focus_pane(tid, pane);
    if let Ok(summary) = focused {
        crate::reconcile::apply(app, &summary);
    }
    if let Some(terminal) = tab.terminal_for(pane) {
        terminal.grab_focus();
    }

    let out = app.attention().notifier.borrow_mut().on_focused(pane);
    dispatch(app, out);
}

/// The window `target` would focus, for a backend that must set an
/// activation token on it before activating `app.focus-pane`.
pub(crate) fn window_for_target(app: &Application, target: &str) -> Option<crate::window::Window> {
    let pane = notify::parse_focus_target(target, &app.attention().nonce)?;
    window_of_pane(app, pane)
}

/// Clean shutdown: withdraws every desktop notification and dismisses toasts.
pub(crate) fn shutdown(app: &Application) {
    app.attention().sink().withdraw_all();
    let mut toasts: Vec<_> = app.attention().toasts.borrow_mut().drain().collect();
    toasts.extend(app.attention().confirmation.take());
    for (_, toast) in toasts {
        toast.dismiss();
    }
}

/// Reads `pane`'s context from the model and the live widgets. `None` when
/// the pane is not (or no longer) on screen anywhere.
fn context_for(app: &Application, pane: PaneId) -> Option<PaneContext> {
    let (
        (wid, tid),
        profile,
        window_number,
        tab_selected,
        tab_position,
        custom_title,
        maximized,
        focused,
    ) = {
        let ws = app.workspace();
        let ws = ws.borrow();
        let (wid, tid) = ws.locate_pane(pane)?;
        let window = ws.window(wid)?;
        let tab = ws.tab(tid)?;
        (
            (wid, tid),
            tab.layout.find_leaf(pane)?.profile.clone(),
            ws.windows().iter().position(|w| w.id == wid)? + 1,
            window.active == tid,
            window.tabs.iter().position(|t| *t == tid)? + 1,
            tab.meta.custom_title.clone(),
            tab.maximized,
            tab.layout.focused(),
        )
    };
    let window = app.window_widget(wid)?;
    let tab = app.tab_widget(tid)?;
    let (window_active, other_window_active) = activity(app, &window);
    let inputs = VisibilityInputs {
        window_active,
        tab_selected,
        hidden_by_maximized: maximized.is_some_and(|z| z != pane),
        overview_open: window.is_overview_open(),
        pane_focused: focused == pane,
    };
    Some(PaneContext {
        window: wid,
        window_number,
        inputs,
        route: RouteInputs {
            routing: app.notifications_global().routing,
            server: app.attention().sink().available(),
            other_window_active,
        },
        settings: app.notification_settings(profile.as_deref()),
        label: notify::origin_label(
            custom_title.as_deref(),
            tab.header_title(pane).as_deref(),
            tab_position,
        ),
    })
}

/// Applies `deliveries`, then repaints indicators if any changed and re-arms
/// the deadline timer.
fn dispatch(app: &Application, deliveries: Vec<Delivery>) {
    let mut repaint = false;
    for delivery in deliveries {
        match delivery {
            Delivery::Bell(bell) => ring(app, &bell),
            Delivery::Toast(toast) => show_toast(app, &toast),
            Delivery::Desktop(notification) => {
                let window = window_of_pane(app, notification.pane);
                let target = app.attention().focus_target(notification.pane);
                app.attention()
                    .sink()
                    .post(&notification, &target, window.as_ref());
            }
            Delivery::WithdrawToast(pane) => dismiss_toast(app, pane),
            Delivery::WithdrawDesktop(pane) => app.attention().sink().withdraw(pane),
            Delivery::Indicators(_) => repaint = true,
        }
    }
    if repaint {
        refresh_indicators(app);
    }
    schedule(app);
}

/// Shows `toast` in the window its [`ToastHost`] names, after dismissing the
/// pane's previous toast wherever that one is, and plays its sound through
/// the event-sound player (which applies the user's switches). The toast is
/// forgotten once it leaves the screen.
fn show_toast(app: &Application, toast: &notify::Toast) {
    dismiss_toast(app, toast.pane);
    let source = window_of_pane(app, toast.pane);
    let window = match toast.host {
        ToastHost::PaneWindow => source.clone(),
        // The pane's window keeps its marks; the toast goes where the user
        // looks. If nothing is active any more, the pane's window shows it.
        ToastHost::ActiveWindow => active_host(app).or(source.clone()),
    };
    let Some(window) = window else {
        return;
    };
    // Naming the window is only useful in another one.
    let label = if Some(&window) == source.as_ref() {
        &toast.source_label
    } else {
        &toast.label
    };
    let shown = show_pane_toast(app, &window, toast.pane, (label, &toast.title, &toast.body));
    if shown.is_some() {
        if let Some(sound) = toast.sound.as_ref().and_then(EventSound::from_choice) {
            crate::event_sound::play(PlayKind::Notification, sound);
        }
    }
    if let Some(shown) = shown {
        let (weak, pane) = (app.downgrade(), toast.pane);
        shown.connect_finished(move |gone| {
            let Some(app) = weak.upgrade() else {
                return;
            };
            // A dismissal from code already holding the map left it there.
            let Ok(mut toasts) = app.attention().toasts.try_borrow_mut() else {
                return;
            };
            if toasts.get(&pane).is_some_and(|t| t.is(gone)) {
                toasts.remove(&pane);
            }
        });
        app.attention()
            .toasts
            .borrow_mut()
            .insert(toast.pane, shown);
    }
}

/// Shows a notification toast from `pane` in `window`'s capped stack: the
/// `(origin, title, body)` lines with the pane's context dot, the colours of
/// [`toast_look`], a click focusing the pane, at the user's toast position.
/// The caller owns which toasts exist.
fn show_pane_toast(
    app: &Application,
    window: &crate::window::Window,
    pane: PaneId,
    (origin, title, body): (&str, &str, &str),
) -> Option<crate::toast::ToastWidget> {
    let target = app.attention().focus_target(pane);
    let (colors, dot) = toast_look(app, window, pane);
    let content = crate::toast::ToastContent {
        origin,
        dot,
        colors,
        title,
        body,
        target: Some(&target),
    };
    window.show_toast(&content, app.notifications_global().toast_position)
}

/// Confirms a copy from `pane` with a toast in its window when the "Confirm
/// Copies" switch is on (read at copy time). The pane is the focused one, so
/// the toast has no origin line. See [`confirm`].
pub(crate) fn confirm_copy(app: &Application, pane: PaneId) {
    if app.config().appearance.copy_toast {
        confirm(app, pane, COPY_TOAST_TITLE);
    }
}

/// Tells the user in `pane`'s window that splitting it was refused for
/// lack of room. See [`confirm`].
pub(crate) fn refuse_split(app: &Application, pane: PaneId) {
    confirm(app, pane, NO_ROOM_TOAST_TITLE);
}

/// Tells the user in `pane`'s window that a zoom-in was refused for lack of
/// room. See [`confirm`].
pub(crate) fn refuse_zoom(app: &Application, pane: PaneId) {
    confirm(app, pane, NO_ZOOM_ROOM_TOAST_TITLE);
}

/// Shows `title` (a msgid, translated here) in a confirmation toast in
/// `pane`'s window, without an origin line; a click dismisses it. Only a
/// toast: it bypasses the notifier, so no routing, rate limit, dedupe, sound,
/// desktop notification or attention. One confirmation app-wide, apart from
/// the pane's notification toast: a new one slides the previous one out and
/// a fresh one in, so every copy (or refused split or zoom) shows.
fn confirm(app: &Application, pane: PaneId, title: &str) {
    let Some(window) = window_of_pane(app, pane) else {
        return;
    };
    let previous = app.attention().confirmation.take();
    if let Some((_, toast)) = previous {
        toast.dismiss();
    }
    let title = gettext(title);
    let content = crate::toast::ToastContent {
        origin: "",
        dot: None,
        colors: toast_look(app, &window, pane).0,
        title: &title,
        body: "",
        target: None,
    };
    let Some(shown) =
        window.show_confirmation_toast(&content, app.notifications_global().toast_position)
    else {
        return;
    };
    let weak = app.downgrade();
    shown.connect_finished(move |gone| {
        let Some(app) = weak.upgrade() else {
            return;
        };
        // A dismissal from code already holding the slot left it there.
        let Ok(mut slot) = app.attention().confirmation.try_borrow_mut() else {
            return;
        };
        if slot.as_ref().is_some_and(|(_, t)| t.is(gone)) {
            *slot = None;
        }
    });
    *app.attention().confirmation.borrow_mut() = Some((pane, shown));
}

/// How a toast for `pane` shown in `window` looks: the colours of
/// [`shown_scheme`], the source pane's attention colour, and its context
/// colour for the origin dot. Once the pane is gone, the window's own palette
/// ([`window_toast_colors`]) and no dot.
fn toast_look(
    app: &Application,
    window: &crate::window::Window,
    pane: PaneId,
) -> (crate::toast::ToastColors, Option<(u8, u8, u8)>) {
    let Some(tab) = tab_of_pane(app, pane) else {
        return (window_toast_colors(app, window), None);
    };
    let config = app.config();
    let themes = app.themes();
    let scheme = shown_scheme(window, &config, &themes);
    (
        crate::toast::ToastColors::on_scheme(&scheme, tab.attention_rgb(pane, &config, &themes)),
        tab.pane_context_rgb(pane),
    )
}

/// The colours of a toast no pane sent, such as a failed settings save: the
/// window's palette, the focused pane's scheme with its accent (libadwaita's
/// under System), as its dialogs wear. The accent keeps its 3:1 contrast on
/// that surface.
pub(crate) fn window_toast_colors(
    app: &Application,
    window: &crate::window::Window,
) -> crate::toast::ToastColors {
    let (scheme, accent) = match window.chrome_scheme() {
        Some(scheme) => (scheme, crate::accent::window_rgb(window)),
        // Before the window's first chrome refresh: derive the accent from
        // the same scheme, so it never falls back to libadwaita's by accident.
        None => {
            let scheme = shown_scheme(window, &app.config(), &app.themes());
            let accent = app
                .notifications_global()
                .accent_color
                .scheme_accent(&scheme)
                .map_or_else(crate::accent::system_rgb, |accent| accent.fill);
            (scheme, accent)
        }
    };
    crate::toast::ToastColors::on_scheme(&scheme, accent)
}

/// The theme of the tab `window` shows (the one most of its panes use, the focused pane's on
/// a tie), so a toast matches the chrome around it; the default profile's when the window
/// shows no tab. Profiles come from `config`, themes from `themes`.
fn shown_scheme(
    window: &crate::window::Window,
    config: &tililix_core::Config,
    themes: &tililix_core::ThemeLibrary,
) -> tililix_core::ColorScheme {
    window
        .selected_tab()
        .and_then(|tab| {
            let schemes: Vec<_> = tab
                .registered_pane_ids()
                .into_iter()
                .map(|p| tab.pane_scheme(p, config, themes))
                .collect();
            let focused = tab.pane_scheme(tab.focused_pane(), config, themes);
            let name = notify::most_used(schemes.iter().map(|s| &s.name), &focused.name)?;
            schemes.iter().find(|s| &s.name == name).cloned()
        })
        .unwrap_or_else(|| {
            let (profile, _) =
                tililix_core::resolve_profile(None, &config.default_profile, &config.profiles);
            tililix_core::color_scheme::resolve_color_scheme(&profile.color_scheme, themes)
                .0
                .clone()
        })
}

fn dismiss_toast(app: &Application, pane: PaneId) {
    let toast = app.attention().toasts.borrow_mut().remove(&pane);
    if let Some(toast) = toast {
        toast.dismiss();
    }
}

/// What a bell's sound setting makes it do.
#[derive(Debug, PartialEq, Eq)]
enum BellSound {
    Silent,
    /// `gdk::Surface::beep()`: the compositor applies its own bell rules.
    DesktopBell,
    /// Through the event-sound player, which applies the user's switches.
    Play(EventSound),
}

/// `sound` is `BellAlert::sound`: `None` when this bell plays nothing.
fn bell_sound(sound: Option<&SoundChoice>) -> BellSound {
    match sound {
        None | Some(SoundChoice::None) => BellSound::Silent,
        Some(SoundChoice::DesktopBell) => BellSound::DesktopBell,
        Some(choice) => EventSound::from_choice(choice).map_or(BellSound::Silent, BellSound::Play),
    }
}

/// Plays the bell's sound and flashes its pane.
fn ring(app: &Application, bell: &notify::BellAlert) {
    match bell_sound(bell.sound.as_ref()) {
        BellSound::Silent => {}
        BellSound::DesktopBell => beep(app, bell.window),
        BellSound::Play(sound) => crate::event_sound::play(PlayKind::Bell, sound),
    }
    if bell.flash {
        if let Some(tab) = tab_of_pane(app, bell.pane) {
            tab.flash_pane(bell.pane);
        }
    }
}

/// `gdk::Surface::beep()` on `window`'s surface: the compositor applies the
/// user's audible and visual bell settings.
fn beep(app: &Application, window: WindowId) {
    // `Window` does not list `Native` among its interfaces; its parent does.
    let surface = app
        .window_widget(window)
        .and_then(|w| w.upcast::<gtk4::Window>().surface());
    if let Some(surface) = surface {
        surface.beep();
    }
}

/// Repaints every tab's indicator and every pane's status widgets, each in
/// its pane's scheme and attention colour.
fn refresh_indicators(app: &Application) {
    let config = app.config();
    let themes = app.themes();
    for tab in app.tab_widgets_snapshot() {
        let panes = tab.registered_pane_ids();
        let (statuses, tab_status) = {
            let notifier = app.attention().notifier.borrow();
            let statuses: Vec<_> = panes
                .iter()
                .map(|p| (*p, notifier.pane_status(*p)))
                .collect();
            (statuses, notifier.tab_status(panes.iter().copied()))
        };
        let focused = tab.focused_pane();
        let colors: HashMap<PaneId, crate::toast::ToastColors> = statuses
            .iter()
            .map(|(pane, _)| {
                let scheme = tab.pane_scheme(*pane, &config, &themes);
                let accent = notify::attention_rgb(
                    tab.pane_context_rgb(*pane),
                    &scheme,
                    config.notifications.accent_color,
                    crate::accent::system_rgb,
                );
                (*pane, crate::toast::ToastColors::on_scheme(&scheme, accent))
            })
            .collect();
        let shown = |status: &notify::PaneStatus| *status != notify::PaneStatus::default();
        // The tab wears the colour of a pane that shows something, the
        // focused one first.
        let tab_pane = statuses
            .iter()
            .filter(|(_, status)| shown(status))
            .map(|(pane, _)| *pane)
            .min_by_key(|pane| *pane != focused)
            .unwrap_or(focused);
        for (pane, status) in &statuses {
            tab.render_pane_status(*pane, status, colors[pane]);
        }
        let tab_color = colors
            .get(&tab_pane)
            .map(|c| c.accent)
            .unwrap_or_else(|| tab.attention_rgb(tab_pane, &config, &themes));

        tab.render_notify_indicator(&tab_status, tab_color);
    }
}

/// Arms one timeout for the notifier's next deadline, replacing any other.
fn schedule(app: &Application) {
    let runtime = app.attention();
    if let Some(id) = runtime.timer.take() {
        id.remove();
    }
    let Some(deadline) = runtime.notifier.borrow().next_deadline() else {
        return;
    };
    let weak = app.downgrade();
    let id = glib::timeout_add_local_once(
        deadline.saturating_duration_since(Instant::now()),
        move || {
            if let Some(app) = weak.upgrade() {
                // Fired: forget the id so `schedule` never removes a finished source.
                app.attention().timer.take();
                poll(&app);
            }
        },
    );
    *runtime.timer.borrow_mut() = Some(id);
}

/// Runs the notifier's due work: trailing-edge flushes and progress expiry.
fn poll(app: &Application) {
    let panes = app.attention().notifier.borrow().tracked_panes();
    let contexts: HashMap<PaneId, PaneContext> = panes
        .into_iter()
        .filter_map(|pane| Some((pane, context_for(app, pane)?)))
        .collect();
    let out = app
        .attention()
        .notifier
        .borrow_mut()
        .poll(Instant::now(), |pane| contexts.get(&pane).cloned());
    dispatch(app, out);
}

fn window_of_pane(app: &Application, pane: PaneId) -> Option<crate::window::Window> {
    let (wid, _) = app.workspace().borrow().locate_pane(pane)?;
    app.window_widget(wid)
}

fn tab_of_pane(app: &Application, pane: PaneId) -> Option<crate::tab::TabWidget> {
    let (_, tid) = app.workspace().borrow().locate_pane(pane)?;
    app.tab_widget(tid)
}

fn default_app() -> Option<Application> {
    gio::Application::default()?.downcast::<Application>().ok()
}

/// Transient chains are short; the bound only guards against a cycle.
const MAX_DIALOG_DEPTH: usize = 8;

/// The Tililix window the user is looking at: the active toplevel if it is
/// one of ours, or the window an active dialog of ours belongs to.
fn active_host(app: &Application) -> Option<crate::window::Window> {
    #[cfg(test)]
    if let Some(forced) = FORCED_ACTIVE.get() {
        return match forced {
            Forced::Only(id) => app.window_widget(id),
            Forced::All(_) => None,
        };
    }
    let active = gtk4::Window::list_toplevels()
        .into_iter()
        .filter_map(|w| w.downcast::<gtk4::Window>().ok())
        .find(|w| w.is_active())?;
    std::iter::successors(Some(active), |w| w.transient_for())
        .take(MAX_DIALOG_DEPTH)
        .find_map(|w| w.downcast::<crate::window::Window>().ok())
        .filter(|w| w.application().as_ref() == Some(app.upcast_ref::<gtk4::Application>()))
}

/// Whether `window` counts as active, and whether another Tililix window
/// does. An active dialog of ours counts as its parent window.
fn activity(app: &Application, window: &crate::window::Window) -> (bool, bool) {
    #[cfg(test)]
    if let Some(forced) = FORCED_ACTIVE.get() {
        return match forced {
            Forced::All(active) => (active, false),
            Forced::Only(id) => {
                let mine = window.window_id() == Some(id);
                (mine, !mine)
            }
        };
    }
    match active_host(app) {
        Some(host) => {
            let mine = host == *window;
            (mine, !mine)
        }
        None => (false, false),
    }
}

/// What display tests state about activation. Under Xvfb with no window
/// manager, no window ever becomes active.
#[cfg(test)]
#[derive(Debug, Clone, Copy)]
enum Forced {
    /// Every window active (`true`), or none.
    All(bool),
    /// Only this window is active.
    Only(WindowId),
}

#[cfg(test)]
thread_local! {
    static FORCED_ACTIVE: Cell<Option<Forced>> = const { Cell::new(None) };
}

/// Overrides every window's activity for this test thread (`None` = real).
#[cfg(test)]
pub(crate) fn force_window_active(active: Option<bool>) {
    FORCED_ACTIVE.set(active.map(Forced::All));
}

/// Makes `window` the only active window for this test thread.
#[cfg(test)]
pub(crate) fn force_only_active(window: WindowId) {
    FORCED_ACTIVE.set(Some(Forced::Only(window)));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn progress_survives_the_signal_encoding() {
        for state in [
            ProgressState::Remove,
            ProgressState::Set(0),
            ProgressState::Set(100),
            ProgressState::Error(None),
            ProgressState::Error(Some(42)),
            ProgressState::Indeterminate,
            ProgressState::Paused(None),
            ProgressState::Paused(Some(7)),
        ] {
            let (kind, value) = encode_progress(state);
            assert_eq!(decode_progress(kind, value), Some(state));
        }
    }

    #[test]
    fn a_bell_sounds_as_its_setting_says() {
        use tililix_core::notify::{EventSound, SoundChoice};
        assert_eq!(
            bell_sound(None),
            BellSound::Silent,
            "rate-limited or masked"
        );
        assert_eq!(bell_sound(Some(&SoundChoice::None)), BellSound::Silent);
        assert_eq!(
            bell_sound(Some(&SoundChoice::DesktopBell)),
            BellSound::DesktopBell
        );
        assert_eq!(
            bell_sound(Some(&SoundChoice::Theme("bell".into()))),
            BellSound::Play(EventSound::Theme("bell".into()))
        );
        assert_eq!(
            bell_sound(Some(&SoundChoice::File("/s/a.ogg".into()))),
            BellSound::Play(EventSound::File("/s/a.ogg".into()))
        );
    }

    #[test]
    fn decoding_rejects_or_clamps_out_of_range_values() {
        assert_eq!(decode_progress(9, 0), None);
        assert_eq!(decode_progress(1, -1), None, "Set needs a value");
        assert_eq!(decode_progress(1, 250), Some(ProgressState::Set(100)));
        assert_eq!(decode_progress(2, 1_000), Some(ProgressState::Error(None)));
    }

    use crate::desktop_sink::DesktopSink;
    use libadwaita as adw;
    use tililix_core::notify::{
        AttentionKind, BellSettings, DesktopNotification, NotificationSettings, Routing,
        ToastPosition,
    };
    use tililix_core::{SplitDirection, TabId};

    /// Longest a test waits for a condition; only reached when it fails.
    const WAIT: std::time::Duration = std::time::Duration::from_secs(10);

    /// Runs what is already pending on the main context, then returns.
    ///
    /// Bounded: an animation that keeps the context busy cannot hold it.
    fn settle() {
        let ctx = glib::MainContext::default();
        for _ in 0..500 {
            if !ctx.iteration(false) {
                return;
            }
        }
    }

    /// Runs the main loop until `done` holds, failing after [`WAIT`].
    fn wait_for(what: &str, done: impl FnMut() -> bool) {
        assert!(
            crate::presenter::test_support::pump_until(WAIT, done),
            "timed out waiting for {what}"
        );
    }

    /// `widget`'s computed CSS `color`: 8-bit RGB and alpha.
    fn computed_color(widget: &impl IsA<gtk4::Widget>) -> ((u8, u8, u8), u8) {
        let c = widget.color();
        let byte = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
        (
            (byte(c.red()), byte(c.green()), byte(c.blue())),
            byte(c.alpha()),
        )
    }

    /// libadwaita's own rules read the variables the window sets: `.accent`
    /// text and a checked switch inside a dialog wear the focused pane's
    /// scheme accent. The switch stands for checks and radios, which read
    /// the same two variables from the same place. This measures the
    /// computed colours; it does not trust the stylesheet.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh dialogs_inherit_the_window_accent"]
    fn dialogs_inherit_the_window_accent() {
        use adw::prelude::*;
        use tililix_core::accent::OnFill;
        let (app, wid, tid) = seeded_app();
        let window = app.window_widget(wid).expect("window");
        let tab = app.tab_widget(tid).expect("tab");
        let config = app.config();
        let accent = config
            .notifications
            .accent_color
            .scheme_accent(&tab.pane_scheme(tab.focused_pane(), &config, &app.themes()))
            .expect("the default setting is not System");
        let label = gtk4::Label::new(Some("accent"));
        label.add_css_class("accent");
        let switch = gtk4::Switch::new();
        switch.set_active(true);
        let content = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
        content.append(&label);
        content.append(&switch);
        let dialog = adw::Dialog::new();
        dialog.set_child(Some(&content));
        dialog.present(Some(&window));
        wait_for("the dialog to map", || {
            label.is_mapped() && switch.is_mapped()
        });
        settle();

        let measured_label = computed_color(&label);
        let measured_switch = computed_color(&switch);
        eprintln!("measured: label {measured_label:?}, switch {measured_switch:?}");
        assert_eq!(
            measured_label,
            (accent.standalone, 255),
            "`.accent` reads the window's --accent-color"
        );
        let on_fill = match accent.on_fill {
            OnFill::White => ((255, 255, 255), 255),
            OnFill::DarkTranslucent => ((0, 0, 0), 204),
        };
        assert_eq!(
            measured_switch, on_fill,
            "switch:checked reads the window's --accent-fg-color"
        );
        dialog.force_close();
    }

    /// One window, one tab. The window counts as active.
    fn seeded_app() -> (Application, WindowId, TabId) {
        crate::test_display::init_test_display();
        libadwaita::init().expect("adw init");
        let app = Application::default();
        crate::cli_ops::open_window(&app, None);
        let (wid, tid) = {
            let ws = app.workspace();
            let ws = ws.borrow();
            (ws.windows()[0].id, ws.windows()[0].tabs[0])
        };
        wait_for("the first window to map", || {
            app.tab_widget(tid).is_some_and(|tab| tab.is_mapped())
        });
        settle();
        force_window_active(Some(true));
        (app, wid, tid)
    }

    /// Adds a second tab, brings the first back to the front, and returns
    /// the background tab and its pane.
    fn with_background_tab(app: &Application, wid: WindowId, first: TabId) -> (TabId, PaneId) {
        let created = app
            .workspace()
            .borrow_mut()
            .new_tab_in_window(wid, 1, None)
            .expect("a second tab");
        let bg = created.created_tabs[0];
        crate::reconcile::apply(app, &created);
        wait_for("the second tab to exist", || app.tab_widget(bg).is_some());
        settle();
        let back = app
            .workspace()
            .borrow_mut()
            .activate_tab(wid, first)
            .expect("the first tab back to the front");
        crate::reconcile::apply(app, &back);
        wait_for("the first tab to come back", || {
            app.tab_widget(first).is_some_and(|tab| tab.is_mapped())
        });
        settle();
        let pane = app
            .workspace()
            .borrow()
            .tab(bg)
            .expect("bg tab")
            .layout
            .focused();
        (bg, pane)
    }

    /// Splits `pane` in `tid`, so closing or moving it leaves the tab alive.
    fn split(app: &Application, tid: TabId, pane: PaneId) {
        let summary = app
            .workspace()
            .borrow_mut()
            .split_pane(tid, pane, SplitDirection::Horizontal, None, false)
            .expect("a split");
        crate::reconcile::apply(app, &summary);
        wait_for("every pane to have a terminal", || {
            let leaves = leaves(app, tid);
            let tab = app.tab_widget(tid);
            tab.is_some_and(|tab| leaves.iter().all(|&p| tab.terminal_for(p).is_some()))
        });
        settle();
    }

    /// Runs one workspace operation and reconciles it; a `NoOp` (already
    /// so) is fine.
    fn apply_op(
        app: &Application,
        op: impl FnOnce(
            &mut tililix_core::Workspace,
        ) -> Result<tililix_core::ChangeSummary, tililix_core::OpError>,
    ) {
        let result = {
            let ws = app.workspace();
            let mut ws = ws.borrow_mut();
            op(&mut ws)
        };
        match result {
            Ok(summary) => crate::reconcile::apply(app, &summary),
            Err(tililix_core::OpError::NoOp) => {}
            Err(e) => panic!("workspace op refused: {e}"),
        }
        settle();
    }

    /// The panes of `tid`, in layout order.
    fn leaves(app: &Application, tid: TabId) -> Vec<PaneId> {
        let ws = app.workspace();
        let ws = ws.borrow();
        ws.tab(tid).expect("tab").layout.leaves()
    }

    /// Adds a light "paper" scheme with a red cursor and a profile wearing
    /// it, makes "plain" (the stock scheme) the default, and returns the
    /// paper scheme.
    fn install_paper_profile(app: &Application) -> tililix_core::ColorScheme {
        let mut config = app.config();
        let mut paper = tililix_core::color_scheme::default_scheme().clone();
        paper.name = "paper".into();
        paper.display_name = "Paper".into();
        paper.background = tililix_core::HexColor {
            r: 250,
            g: 240,
            b: 230,
        };
        paper.cursor = tililix_core::HexColor {
            r: 0xd0,
            g: 0x10,
            b: 0x10,
        };
        app.set_themes_for_test(tililix_core::ThemeLibrary::from_schemes([paper.clone()]));
        let profile = tililix_core::Profile {
            color_scheme: "paper".into(),
            ..Default::default()
        };
        for (name, profile) in [("plain", Default::default()), ("paper", profile)] {
            config
                .add_profile(name.into(), profile)
                .expect("a fresh profile name");
        }
        config.set_default_profile("plain").expect("it exists");
        app.set_config_for_test(config);
        paper
    }

    /// The window accent is the focused pane's scheme accent: it moves with
    /// the focus, follows the setting, and disappears under System.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh the_window_accent_follows_the_focused_pane_and_the_setting"]
    fn the_window_accent_follows_the_focused_pane_and_the_setting() {
        use tililix_core::notify::AccentColor;
        let (app, wid, tid) = seeded_app();
        let paper = install_paper_profile(&app);
        let plain_pane = leaves(&app, tid)[0];
        split(&app, tid, plain_pane);
        let paper_pane = *leaves(&app, tid)
            .iter()
            .find(|p| **p != plain_pane)
            .expect("the split's new pane");
        apply_op(&app, |ws| {
            ws.set_pane_profile(tid, paper_pane, Some("paper".into()))
        });
        let window = app.window_widget(wid).expect("window");
        let plain =
            app.tab_widget(tid)
                .expect("tab")
                .pane_scheme(plain_pane, &app.config(), &app.themes());
        let fill_var = |scheme: &tililix_core::ColorScheme, setting: AccentColor| {
            let accent = setting.scheme_accent(scheme).expect("not System");
            format!(
                "--accent-bg-color: {};",
                crate::scoped_css::rgb(accent.fill)
            )
        };
        assert_ne!(
            fill_var(&paper, AccentColor::Auto),
            fill_var(&plain, AccentColor::Auto),
            "the two schemes must differ for this test to mean anything"
        );
        assert_ne!(
            fill_var(&plain, AccentColor::Auto),
            fill_var(&plain, AccentColor::Blue)
        );

        apply_op(&app, |ws| ws.focus_pane(tid, paper_pane));
        let css = window.chrome_css_text();
        assert!(css.contains(&fill_var(&paper, AccentColor::Auto)), "{css}");

        apply_op(&app, |ws| ws.focus_pane(tid, plain_pane));
        let css = window.chrome_css_text();
        assert!(css.contains(&fill_var(&plain, AccentColor::Auto)), "{css}");

        let mut config = app.config();
        config.notifications.accent_color = AccentColor::Blue;
        app.set_config_for_test(config.clone());
        app.apply_config_changes(&config, tililix_core::ConfigChange::NOTIFICATIONS_GLOBAL);
        let css = window.chrome_css_text();
        assert!(
            css.contains(&fill_var(&plain, AccentColor::Blue)),
            "the setting recolours the window: {css}"
        );

        config.notifications.accent_color = AccentColor::System;
        app.set_config_for_test(config.clone());
        app.apply_config_changes(&config, tililix_core::ConfigChange::NOTIFICATIONS_GLOBAL);
        let css = window.chrome_css_text();
        assert!(!css.contains("--accent-bg-color:"), "{css}");
    }

    /// A toast no pane sent (a failed save) wears the window's palette: the
    /// focused pane's scheme for its surface and that scheme's accent, even
    /// when most of the tab's panes show another scheme, so the accent keeps
    /// its contrast against the surface it sits on.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh a_paneless_toast_wears_the_window_palette"]
    fn a_paneless_toast_wears_the_window_palette() {
        use tililix_core::notify::AccentColor;
        let (app, wid, tid) = seeded_app();
        let paper = install_paper_profile(&app);
        let first = leaves(&app, tid)[0];
        split(&app, tid, first);
        split(&app, tid, first);
        let all = leaves(&app, tid);
        assert_eq!(all.len(), 3);
        let paper_pane = *all.last().expect("three panes");
        apply_op(&app, |ws| {
            ws.set_pane_profile(tid, paper_pane, Some("paper".into()))
        });
        apply_op(&app, |ws| ws.focus_pane(tid, paper_pane));
        let window = app.window_widget(wid).expect("window");

        let colors = window_toast_colors(&app, &window);
        let paper_bg = (paper.background.r, paper.background.g, paper.background.b);
        let paper_fill = AccentColor::Auto
            .scheme_accent(&paper)
            .expect("not System")
            .fill;
        assert_eq!(
            colors.background, paper_bg,
            "the focused pane's surface, though two panes of three are plain"
        );
        assert_eq!(colors.accent, paper_fill, "the focused pane's accent");
        let unit = |(r, g, b): (u8, u8, u8)| {
            (
                f64::from(r) / 255.0,
                f64::from(g) / 255.0,
                f64::from(b) / 255.0,
            )
        };
        let contrast =
            tililix_core::color::contrast_ratio(unit(colors.accent), unit(colors.background));
        assert!(
            contrast >= tililix_core::accent::MIN_FILL_CONTRAST,
            "accent on surface: {contrast}"
        );
    }

    fn page_of(app: &Application, tid: TabId) -> adw::TabPage {
        let tab = app.tab_widget(tid).expect("tab widget");
        crate::window::find_page_in_any_view(tab.upcast_ref::<gtk4::Widget>())
            .expect("a page")
            .1
    }

    fn live_toast(app: &Application, pane: PaneId) -> bool {
        app.attention()
            .toasts
            .borrow()
            .get(&pane)
            .is_some_and(|t| t.is_live())
    }

    fn toast_of(app: &Application, pane: PaneId) -> crate::toast::ToastWidget {
        app.attention()
            .toasts
            .borrow()
            .get(&pane)
            .cloned()
            .expect("a toast for the pane")
    }

    fn widgets(
        app: &Application,
        tid: TabId,
        pane: PaneId,
    ) -> crate::pane_status::PaneStatusWidgets {
        app.tab_widget(tid)
            .and_then(|t| t.pane_status_widgets(pane))
            .expect("status widgets")
    }

    #[derive(Default)]
    struct RecordingSink {
        posted: RefCell<Vec<(PaneId, String)>>,
        withdrawn: RefCell<Vec<PaneId>>,
        available: Cell<bool>,
    }

    impl DesktopSink for RecordingSink {
        fn post(
            &self,
            n: &DesktopNotification,
            _target: &str,
            _window: Option<&crate::window::Window>,
        ) {
            self.posted.borrow_mut().push((n.pane, n.summary.clone()));
        }

        fn withdraw(&self, pane: PaneId) {
            self.withdrawn.borrow_mut().push(pane);
        }

        fn withdraw_all(&self) {}

        fn available(&self) -> bool {
            self.available.get()
        }
    }

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh background_tab_notification_toasts_and_show_focuses_the_pane"]
    fn background_tab_notification_toasts_and_show_focuses_the_pane() {
        let (app, wid, first) = seeded_app();
        let (bg, pane) = with_background_tab(&app, wid, first);

        on_desktop_notification(&app, pane, "build", "done");
        settle();
        let page = page_of(&app, bg);
        assert!(page.needs_attention());
        assert_eq!(page.indicator_tooltip().as_str(), "1 unread notification");
        assert!(page.indicator_icon().is_some());
        assert!(live_toast(&app, pane), "a toast for the background pane");

        // A click activates the main button's action with its target.
        let main = toast_of(&app, pane).main_button();
        assert_eq!(main.action_name().as_deref(), Some("app.focus-pane"));
        let target = main
            .action_target_value()
            .and_then(|v| v.str().map(str::to_owned))
            .expect("a target");
        assert_eq!(target, app.attention().focus_target(pane));
        focus_pane_from_target(&app, &target);
        settle();

        let ws = app.workspace();
        assert_eq!(ws.borrow().window(wid).expect("window").active, bg);
        assert_eq!(ws.borrow().tab(bg).expect("tab").layout.focused(), pane);
        assert!(!page.needs_attention(), "focusing clears the tab");
        assert!(!live_toast(&app, pane), "focusing withdraws the toast");
    }

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh show_unmaximizes_a_sibling_hiding_the_pane"]
    fn show_unmaximizes_a_sibling_hiding_the_pane() {
        let (app, _wid, tid) = seeded_app();
        let tab = app.tab_widget(tid).expect("tab");
        let first = tab.focused_pane();
        tab.split_focused(SplitDirection::Horizontal, None);
        settle();
        let hidden = tab.focused_pane();
        assert_ne!(hidden, first);
        tab.toggle_maximize(first);
        settle();
        assert_eq!(
            app.workspace().borrow().tab(tid).expect("tab").maximized,
            Some(first)
        );

        on_desktop_notification(&app, hidden, "build", "done");
        settle();
        assert!(
            live_toast(&app, hidden),
            "a pane behind a maximised sibling counts as hidden"
        );

        let target = app.attention().focus_target(hidden);
        focus_pane_from_target(&app, &target);
        settle();
        let ws = app.workspace();
        let ws = ws.borrow();
        let model = ws.tab(tid).expect("tab");
        assert_eq!(model.maximized, None);
        assert_eq!(model.layout.focused(), hidden);
    }

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh a_stale_nonce_changes_nothing"]
    fn a_stale_nonce_changes_nothing() {
        let (app, wid, first) = seeded_app();
        let (bg, pane) = with_background_tab(&app, wid, first);
        on_desktop_notification(&app, pane, "build", "done");
        settle();

        let forged = tililix_core::notify::focus_target("0123456789abcdef", pane);
        assert_ne!(
            forged,
            app.attention().focus_target(pane),
            "really a different nonce"
        );
        focus_pane_from_target(&app, &forged);
        settle();
        assert_eq!(
            app.workspace().borrow().window(wid).expect("window").active,
            first
        );
        assert!(page_of(&app, bg).needs_attention());
        assert!(live_toast(&app, pane));

        // The same pane with our nonce does switch: the no-op above was the nonce.
        focus_pane_from_target(&app, &app.attention().focus_target(pane));
        settle();
        assert_eq!(
            app.workspace().borrow().window(wid).expect("window").active,
            bg
        );
    }

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh the_focus_action_is_registered_and_routes_its_target"]
    fn the_focus_action_is_registered_and_routes_its_target() {
        let (app, wid, first) = seeded_app();
        // `seeded_app` never runs `startup`, where the action is installed.
        assert!(app.lookup_action("focus-pane").is_none());
        install_focus_action(&app);
        let action = app.lookup_action("focus-pane").expect("registered");
        assert_eq!(
            action.parameter_type().as_deref(),
            Some(glib::VariantTy::STRING)
        );

        let (bg, pane) = with_background_tab(&app, wid, first);
        let target = app.attention().focus_target(pane);
        // Through the action itself: an unregistered application refuses
        // `g_application_activate_action`.
        action.activate(Some(&target.to_variant()));
        settle();
        assert_eq!(
            app.workspace().borrow().window(wid).expect("window").active,
            bg
        );
    }

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh window_activation_clears_the_focused_pane"]
    fn window_activation_clears_the_focused_pane() {
        let (app, _wid, tid) = seeded_app();
        let sink = Rc::new(RecordingSink::default());
        app.attention()
            .set_desktop_sink(sink.clone() as Rc<dyn DesktopSink>);
        let pane = app.tab_widget(tid).expect("tab").focused_pane();

        force_window_active(Some(false));
        on_desktop_notification(&app, pane, "build", "done");
        settle();
        let posted = sink.posted.borrow().clone();
        assert_eq!(posted.len(), 1);
        assert_eq!(posted[0].1, "build", "the title alone: {posted:?}");
        assert!(widgets(&app, tid, pane).highlighted());

        force_window_active(Some(true));
        resync(&app);
        settle();
        assert!(!widgets(&app, tid, pane).highlighted());
        assert_eq!(*sink.withdrawn.borrow(), vec![pane]);
        assert_eq!(
            app.attention()
                .notifier
                .borrow()
                .pane_status(pane)
                .highlight,
            None
        );
    }

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh progress_shows_on_the_pane_and_its_tab"]
    fn progress_shows_on_the_pane_and_its_tab() {
        let (app, wid, first) = seeded_app();
        let (bg, pane) = with_background_tab(&app, wid, first);
        on_progress(&app, pane, ProgressState::Set(40));
        settle();
        let page = page_of(&app, bg);
        assert!(page.indicator_icon().is_some());
        assert_eq!(page.indicator_tooltip().as_str(), "40%");
        assert!(!page.needs_attention());
        assert_eq!(
            widgets(&app, bg, pane).corner_text().as_deref(),
            Some("40%")
        );

        on_progress(&app, pane, ProgressState::Remove);
        settle();
        assert!(page.indicator_icon().is_none());
        assert!(!widgets(&app, bg, pane).corner_shown());
    }

    /// The tab page shows the bell: needs-attention, the bell icon, "Bell".
    fn assert_bell_on_tab(app: &Application, tid: TabId) {
        let page = page_of(app, tid);
        assert!(page.needs_attention(), "the bell marks its tab");
        assert_eq!(page.indicator_tooltip().as_str(), "Bell");
        let icon = page.indicator_icon().expect("an indicator icon");
        let names = icon
            .downcast::<gio::ThemedIcon>()
            .expect("a themed icon")
            .names();
        assert!(
            names.iter().any(|n| n == "tililix-bell-symbolic"),
            "{names:?}"
        );
    }

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh a_bell_from_a_background_terminal_marks_its_tab"]
    fn a_bell_from_a_background_terminal_marks_its_tab() {
        let (app, wid, first) = seeded_app();
        let (bg, pane) = with_background_tab(&app, wid, first);
        let terminal = app
            .tab_widget(bg)
            .and_then(|t| t.terminal_for(pane))
            .expect("the background terminal");
        terminal.process_output(b"\x07");
        settle();
        assert_bell_on_tab(&app, bg);
    }

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh a_bell_in_an_inactive_window_marks_an_unselected_tab"]
    fn a_bell_in_an_inactive_window_marks_an_unselected_tab() {
        let (app, wid, first) = seeded_app();
        let (bg, pane) = with_background_tab(&app, wid, first);
        force_window_active(Some(false));
        let terminal = app
            .tab_widget(bg)
            .and_then(|t| t.terminal_for(pane))
            .expect("the background terminal");
        terminal.process_output(b"\x07");
        settle();
        assert_bell_on_tab(&app, bg);
    }

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh a_bell_with_flash_flashes_the_lone_panes_window_bar"]
    fn a_bell_with_flash_flashes_the_lone_panes_window_bar() {
        let (app, wid, tid) = seeded_app();
        let mut config = app.config();
        config.profiles.insert(
            config.default_profile.clone(),
            tililix_core::Profile {
                notifications: NotificationSettings {
                    bell: BellSettings {
                        flash: true,
                        ..Default::default()
                    },
                    ..Default::default()
                },
                ..Default::default()
            },
        );
        app.set_config_for_test(config);
        let pane = app.tab_widget(tid).expect("tab").focused_pane();

        let window = app.window_widget(wid).expect("the window");
        let flash = window.bar_flash();
        let accent = widgets(&app, tid, pane).attention_color();
        on_bell(&app, pane);
        wait_for("the flash to start on a laid-out bar", || {
            flash.tint_now().is_some() && flash.widget().parent().is_some_and(|bar| bar.width() > 0)
        });
        let (spread, color, alpha) = flash.tint_now().expect("the window bar flashes");
        assert!(spread < 1.0, "it starts as a circle that spreads: {spread}");
        assert_eq!(color, accent, "in the pane's attention colour");
        assert!((alpha - 0.25).abs() < 1e-9, "as a tint: {alpha}");
        let bar = flash.widget().parent().expect("the bar overlay");
        assert!(bar.width() > 0, "the bar is laid out");
        assert_eq!(flash.widget().width(), bar.width(), "across the whole bar");
        assert_eq!(flash.widget().height(), bar.height(), "and its height");
        assert!(
            flash
                .widget()
                .next_sibling()
                .is_some_and(|contents| contents.has_css_class("toolbar")),
            "under the bar's contents"
        );
        assert!(
            !widgets(&app, tid, pane).flash_shown(),
            "a lone pane has no header to flash, and the terminal never flashes"
        );
        let status = widgets(&app, tid, pane);
        assert_eq!(
            status.bell_shown(),
            Some(crate::pane_status::Placement::Corner),
            "a bell shows in the corner, as its own pill"
        );
        wait_for("the flash to end", || !flash.running());
        assert!(!flash.running(), "the flash ends on its own");
        assert!(flash.tint_now().is_none(), "after its fade-out");
        assert!(!flash.ticking(), "and stops redrawing");
        assert_eq!(
            status.bell_shown(),
            Some(crate::pane_status::Placement::Corner),
            "the bell outlasts the flash"
        );
        wait_for("the bell to go", || !status.bell_running());
        assert!(!status.bell_running(), "the bell is gone");
        assert_eq!(status.bell_shown(), None);
        assert_eq!(
            app.attention()
                .notifier
                .borrow()
                .pane_status(pane)
                .highlight,
            None,
            "a bell in the focused pane marks nothing"
        );
    }

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh an_open_overview_backgrounds_the_pane_and_toasts_above_it"]
    fn an_open_overview_backgrounds_the_pane_and_toasts_above_it() {
        let (app, wid, tid) = seeded_app();
        let window = app.window_widget(wid).expect("window");
        let (toasts, overview) = window.toast_layer_and_overview();
        overview.set_open(true);
        settle();
        let pane = app.tab_widget(tid).expect("tab").focused_pane();

        on_desktop_notification(&app, pane, "build", "done");
        settle();
        assert!(live_toast(&app, pane), "an open overview hides every pane");
        assert!(page_of(&app, tid).needs_attention());
        assert!(
            overview.is_ancestor(toasts.widget()),
            "toasts render above the overview, not under it"
        );
        assert!(toast_of(&app, pane).alert().is_ancestor(toasts.widget()));
    }

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh indicators_follow_a_pane_moved_to_another_tab"]
    fn indicators_follow_a_pane_moved_to_another_tab() {
        let (app, wid, first) = seeded_app();
        let (bg, pane) = with_background_tab(&app, wid, first);
        split(&app, bg, pane);
        // An inactive window keeps the moved pane's marks: nothing is focused.
        force_window_active(Some(false));
        on_desktop_notification(&app, pane, "build", "done");
        settle();
        assert!(page_of(&app, bg).needs_attention());
        assert!(!page_of(&app, first).needs_attention());

        let target = app
            .workspace()
            .borrow()
            .tab(first)
            .expect("first tab")
            .layout
            .focused();
        let moved = app
            .workspace()
            .borrow_mut()
            .move_pane_to_tab(bg, pane, first, target, tililix_core::DragQuadrant::Right)
            .expect("a move");
        crate::reconcile::apply(&app, &moved);
        settle();
        assert!(!page_of(&app, bg).needs_attention(), "the old tab lets go");
        assert!(
            page_of(&app, first).needs_attention(),
            "the new tab takes it"
        );
        assert!(widgets(&app, first, pane).highlighted());
    }

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh indicators_follow_a_pane_torn_off_to_a_new_window"]
    fn indicators_follow_a_pane_torn_off_to_a_new_window() {
        let (app, wid, first) = seeded_app();
        let (bg, pane) = with_background_tab(&app, wid, first);
        split(&app, bg, pane);
        force_window_active(Some(false));
        on_desktop_notification(&app, pane, "build", "done");
        settle();
        assert!(page_of(&app, bg).needs_attention());

        let torn = app
            .workspace()
            .borrow_mut()
            .tear_off_pane_to_new_window(bg, pane)
            .expect("a tear-off");
        crate::reconcile::apply(&app, &torn);
        settle();
        let (new_wid, new_tab) = app
            .workspace()
            .borrow()
            .locate_pane(pane)
            .expect("the pane lives on");
        assert_ne!(new_wid, wid);
        assert!(!page_of(&app, bg).needs_attention(), "the old tab lets go");
        assert!(
            page_of(&app, new_tab).needs_attention(),
            "the new tab takes it"
        );
    }

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh closing_a_pane_withdraws_its_toast_and_clears_its_tab"]
    fn closing_a_pane_withdraws_its_toast_and_clears_its_tab() {
        let (app, wid, first) = seeded_app();
        let (bg, pane) = with_background_tab(&app, wid, first);
        split(&app, bg, pane);
        on_desktop_notification(&app, pane, "build", "done");
        settle();
        assert!(live_toast(&app, pane));
        assert!(page_of(&app, bg).needs_attention());

        let closed = app
            .workspace()
            .borrow_mut()
            .close_pane(bg, pane)
            .expect("a close");
        crate::reconcile::apply(&app, &closed);
        settle();
        assert!(
            !live_toast(&app, pane),
            "a closed pane's toast goes with it"
        );
        assert!(!page_of(&app, bg).needs_attention());
        assert!(page_of(&app, bg).indicator_icon().is_none());
    }

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh progress_states_show_their_badge"]
    fn progress_states_show_their_badge() {
        let (app, _wid, tid) = seeded_app();
        let pane = app.tab_widget(tid).expect("tab").focused_pane();
        let w = widgets(&app, tid, pane);
        on_progress(&app, pane, ProgressState::Indeterminate);
        settle();
        assert!(w.corner_shown());
        assert!(w.pulsing(), "indeterminate progress pulses");
        assert_eq!(w.corner_text(), None, "without text");
        on_progress(&app, pane, ProgressState::Error(Some(30)));
        settle();
        assert!(!w.pulsing());
        assert_eq!(w.corner_text().as_deref(), Some("Failed"));
        on_progress(&app, pane, ProgressState::Paused(Some(30)));
        settle();
        assert_eq!(w.corner_text().as_deref(), Some("30%"));
    }

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh a_single_pane_tab_shows_its_status_in_the_corner"]
    fn a_single_pane_tab_shows_its_status_in_the_corner() {
        let (app, _wid, tid) = seeded_app();
        let tab = app.tab_widget(tid).expect("tab");
        let pane = tab.focused_pane();
        force_window_active(Some(false));
        on_progress(&app, pane, ProgressState::Set(40));
        on_bell(&app, pane);
        settle();
        let w = widgets(&app, tid, pane);
        assert!(w.corner_shown());
        assert_eq!(w.corner_text().as_deref(), Some("40%"));
        assert_eq!(
            w.corner_attention_icon().as_deref(),
            Some("tililix-bell-symbolic")
        );
        assert!(w.corner_tinted(), "every corner pill wears the tint");
        assert!(
            !w.corner_can_target(),
            "clicks and selections go to the terminal"
        );
        assert_eq!(w.header_text(), None, "a lone pane has no header");
        let cell = tab
            .terminal_for(pane)
            .and_then(|t| t.cell_height())
            .expect("a cell height");
        let bounds = w.corner_bounds().expect("the corner is allocated");
        assert!(
            f64::from(bounds.height()) <= cell,
            "{} px > one {cell} px row",
            bounds.height()
        );
        assert!(
            w.corner_right_gap()
                .is_some_and(|gap| gap >= crate::pane_status::SCROLLBAR_CLEARANCE as f32 - 0.5),
            "left of the overlay scrollbar"
        );

        tab.split_focused(SplitDirection::Horizontal, None);
        settle();
        resync(&app);
        settle();
        let w = widgets(&app, tid, pane);
        assert!(!w.corner_shown(), "a split pane has a header");
        assert_eq!(w.header_text().as_deref(), Some("40%"));
        assert!(w.highlighted());
        assert!(
            tab.header_revealed(pane),
            "an unfocused header showing status stays up"
        );
    }

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh an_unfocused_split_pane_gets_a_tinted_pinned_header"]
    fn an_unfocused_split_pane_gets_a_tinted_pinned_header() {
        let (app, _wid, tid) = seeded_app();
        let tab = app.tab_widget(tid).expect("tab");
        let first = tab.focused_pane();
        tab.split_focused(SplitDirection::Horizontal, None);
        settle();
        assert_ne!(tab.focused_pane(), first);
        assert!(
            !tab.header_revealed(first),
            "precondition: an unfocused header hides"
        );

        on_desktop_notification(&app, first, "build", "done");
        settle();
        let w = widgets(&app, tid, first);
        assert!(w.header_tinted());
        assert!(w.highlighted());
        assert!(!w.corner_shown());
        assert!(tab.header_revealed(first), "attention keeps the header up");

        let out = app.attention().notifier.borrow_mut().on_focused(first);
        dispatch(&app, out);
        settle();
        assert!(!w.header_tinted(), "seeing the pane clears the tint");
        assert!(
            !tab.header_revealed(first),
            "the header follows focus again"
        );
    }

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh the_corner_indicator_fades_under_the_pointer"]
    fn the_corner_indicator_fades_under_the_pointer() {
        let (app, _wid, tid) = seeded_app();
        let pane = app.tab_widget(tid).expect("tab").focused_pane();
        on_progress(&app, pane, ProgressState::Set(40));
        settle();
        let w = widgets(&app, tid, pane);
        let b = w.corner_bounds().expect("the corner is allocated");
        let centre = (
            f64::from(b.x() + b.width() / 2.0),
            f64::from(b.y() + b.height() / 2.0),
        );
        w.pointer_at(Some(centre));
        assert!(w.corner_faded(), "fades while the pointer is over it");
        w.pointer_at(Some((1.0, f64::from(b.y() + b.height()) + 40.0)));
        assert!(!w.corner_faded(), "comes back when it leaves");
        w.pointer_at(Some(centre));
        w.pointer_at(None);
        assert!(!w.corner_faded(), "and when the pointer leaves the pane");
    }

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh attention_takes_the_scheme_accent_or_the_context_colour"]
    fn attention_takes_the_scheme_accent_or_the_context_colour() {
        use tililix_core::accent::AccentSource;
        use tililix_core::notify::AccentColor;
        let (app, wid, first) = seeded_app();
        let (bg, pane) = with_background_tab(&app, wid, first);
        split(&app, bg, pane);
        let tab = app.tab_widget(bg).expect("tab");
        let config = app.config();
        let scheme = tab.pane_scheme(pane, &config, &app.themes());
        let accent = |s| tililix_core::accent::derive_accent(&scheme, s).fill;

        force_window_active(Some(false));
        on_desktop_notification(&app, pane, "build", "done");
        on_progress(&app, pane, ProgressState::Set(40));
        settle();
        assert_eq!(
            widgets(&app, bg, pane).color(),
            Some(accent(AccentSource::Auto)),
            "the theme accent by default"
        );

        let mut config = app.config();
        config.notifications.accent_color = AccentColor::Blue;
        app.set_config_for_test(config);
        resync(&app);
        settle();
        assert_eq!(
            widgets(&app, bg, pane).color(),
            Some(accent(AccentSource::Ansi(4)))
        );

        let tag = tililix_core::context::ContextTag {
            color: tililix_core::context::ContextColorSpec::Harmonized {
                hue: 300.0,
                chroma: 60.0,
            },
        };
        let tagged = app
            .workspace()
            .borrow_mut()
            .set_pane_context(bg, pane, Some(tag))
            .expect("a context colour");
        crate::reconcile::apply(&app, &tagged);
        tab.update_context_visuals();
        resync(&app);
        settle();
        let context = tab.pane_context_rgb(pane).expect("a context colour");
        assert_eq!(
            widgets(&app, bg, pane).color(),
            Some(context),
            "a context colour wins"
        );
    }

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh system_accent_comes_from_libadwaita"]
    fn system_accent_comes_from_libadwaita() {
        use tililix_core::notify::AccentColor;
        let (app, wid, first) = seeded_app();
        let (bg, pane) = with_background_tab(&app, wid, first);
        let tab = app.tab_widget(bg).expect("tab");
        force_window_active(Some(false));
        on_progress(&app, pane, ProgressState::Set(40));
        let mut config = app.config();
        config.notifications.accent_color = AccentColor::System;
        app.set_config_for_test(config.clone());
        resync(&app);
        settle();
        let system = crate::accent::system_rgb();
        assert_eq!(tab.attention_rgb(pane, &config, &app.themes()), system);
        assert_eq!(widgets(&app, bg, pane).color(), Some(system));
    }

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh selection_wears_the_pane_accent"]
    fn selection_wears_the_pane_accent() {
        use tililix_core::accent::{derive_accent, selection_alpha, AccentSource};
        use tililix_core::notify::AccentColor;
        let (app, _wid, first) = seeded_app();
        let tab = app.tab_widget(first).expect("tab");
        let pane = tab.focused_pane();
        let terminal = tab.terminal_for(pane).expect("terminal");
        let config = app.config();
        let scheme = tab.pane_scheme(pane, &config, &app.themes());
        let rgb = |c: tililix_core::HexColor| (c.r, c.g, c.b);
        let rgba = |(r, g, b): (u8, u8, u8), a: f64| {
            (
                f64::from(r) / 255.0,
                f64::from(g) / 255.0,
                f64::from(b) / 255.0,
                a,
            )
        };
        let expect = |fill| {
            rgba(
                fill,
                selection_alpha(rgb(scheme.foreground), rgb(scheme.background), fill),
            )
        };

        resync(&app);
        settle();
        assert_eq!(
            terminal.selection_color(),
            expect(derive_accent(&scheme, AccentSource::Auto).fill),
            "the theme accent by default"
        );

        let mut config = app.config();
        config.notifications.accent_color = AccentColor::Red;
        app.set_config_for_test(config);
        resync(&app);
        settle();
        assert_eq!(
            terminal.selection_color(),
            expect(derive_accent(&scheme, AccentSource::Ansi(1)).fill),
            "follows the setting"
        );
    }

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh a_toast_wears_the_scheme_of_the_tab_on_screen"]
    fn a_toast_wears_the_scheme_of_the_tab_on_screen() {
        let (app, wid, first) = seeded_app();
        let (source, pane) = with_background_tab(&app, wid, first);
        let (other, _) = with_background_tab(&app, wid, first);
        let paper = (250, 240, 230);
        let mut config = app.config();
        let mut scheme = tililix_core::color_scheme::default_scheme().clone();
        scheme.name = "paper".into();
        scheme.display_name = "Paper".into();
        scheme.background = tililix_core::HexColor {
            r: paper.0,
            g: paper.1,
            b: paper.2,
        };
        app.set_themes_for_test(tililix_core::ThemeLibrary::from_schemes([scheme]));

        let profile = tililix_core::Profile {
            color_scheme: "paper".into(),
            ..Default::default()
        };
        for (name, profile) in [("plain", Default::default()), ("paper", profile)] {
            config
                .add_profile(name.into(), profile)
                .expect("a fresh profile name");
        }
        config.set_default_profile("plain").expect("it exists");
        app.set_config_for_test(config);
        for tid in [source, other] {
            let summary = app
                .workspace()
                .borrow_mut()
                .set_tab_profile(tid, Some("paper".into()))
                .expect("a profile switch");
            crate::reconcile::apply(&app, &summary);
        }
        settle();

        on_desktop_notification(&app, pane, "build", "done");
        settle();
        let toast = toast_of(&app, pane);
        assert_ne!(
            toast.colors().background,
            paper,
            "the tab on screen's scheme, not the source tab's"
        );

        let switched = app
            .workspace()
            .borrow_mut()
            .activate_tab(wid, other)
            .expect("another tab to the front");
        crate::reconcile::apply(&app, &switched);
        settle();
        assert!(live_toast(&app, pane), "the source pane is still hidden");
        assert_eq!(
            toast.colors().background,
            paper,
            "a tab switch recolours the toast"
        );
    }

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh a_toast_names_its_origin_with_the_context_dot"]
    fn a_toast_names_its_origin_with_the_context_dot() {
        let (app, wid, first) = seeded_app();
        // Panes run `cat`: a shell would retitle its pane at an unpredictable moment.
        let mut config = app.config();
        let default = config.default_profile.clone();
        config.profiles.entry(default).or_default().shell = "cat".into();
        app.set_config_for_test(config);
        let (bg, lone) = with_background_tab(&app, wid, first);
        on_desktop_notification(&app, lone, "build", "done");
        settle();
        let toast = toast_of(&app, lone);
        let header = app.tab_widget(bg).and_then(|t| t.header_title(lone));
        let header = header.expect("the pane has a header");
        assert_eq!(
            toast.texts()[0],
            notify::origin_label(None, Some(&header), 2),
            "the origin is the pane header's text"
        );
        assert!(!toast.has_dot(), "no context colour, no dot");
        assert_eq!(toast.texts()[1], "build", "the title follows the origin");

        split(&app, bg, lone);
        let tag = tililix_core::context::ContextTag {
            color: tililix_core::context::ContextColorSpec::Harmonized {
                hue: 120.0,
                chroma: 50.0,
            },
        };
        let tagged = app
            .workspace()
            .borrow_mut()
            .set_pane_context(bg, lone, Some(tag))
            .expect("a context colour");
        crate::reconcile::apply(&app, &tagged);
        settle();
        // A program-set header title reaches the toast sanitised; the
        // signal and the notification run back to back so the shell cannot
        // retitle the pane in between.
        let terminal = app.tab_widget(bg).and_then(|t| t.terminal_for(lone));
        terminal
            .expect("the pane's terminal")
            .set_title_for_test("vim \u{202e}notes\u{7}");
        on_desktop_notification(&app, lone, "test", "done");
        // The second notification is held back by the one-per-second limit.
        wait_for("the held-back toast", || {
            app.attention().toasts.borrow().get(&lone).is_some_and(|t| {
                t.is_live() && t.texts().get(1).map(String::as_str) == Some("test")
            })
        });
        let toast = toast_of(&app, lone);
        assert_eq!(
            toast.texts()[0],
            "vim notes",
            "a split tab names the header, no pane number"
        );
        assert!(toast.has_dot(), "the context dot leads the origin");
    }

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh closing_a_toast_keeps_the_pane_marked"]
    fn closing_a_toast_keeps_the_pane_marked() {
        let (app, wid, first) = seeded_app();
        let (bg, pane) = with_background_tab(&app, wid, first);
        on_desktop_notification(&app, pane, "build", "done");
        settle();
        toast_of(&app, pane).close_button().emit_clicked();
        settle();
        assert!(!live_toast(&app, pane));
        assert!(
            page_of(&app, bg).needs_attention(),
            "the tab keeps its mark"
        );
        assert_eq!(
            app.attention().notifier.borrow().tab_status([pane]).unread,
            1
        );
    }

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh a_finished_toast_is_forgotten"]
    fn a_finished_toast_is_forgotten() {
        let (app, wid, first) = seeded_app();
        let (_, pane) = with_background_tab(&app, wid, first);
        on_desktop_notification(&app, pane, "build", "done");
        settle();
        toast_of(&app, pane).close_button().emit_clicked();
        settle();
        assert!(
            !app.attention().toasts.borrow().contains_key(&pane),
            "a closed toast is dropped, not kept until the next one"
        );
    }

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh a_toast_falling_back_to_its_own_window_names_no_window"]
    fn a_toast_falling_back_to_its_own_window_names_no_window() {
        let (app, wid, tid) = seeded_app();
        set_routing(&app, Routing::PreferInWindow);
        let pane = app.tab_widget(tid).expect("tab").focused_pane();
        // Another window counts as active, but it is gone by the time the
        // toast shows: the toast falls back to the pane's own window.
        force_only_active(WindowId(uuid::Uuid::new_v4()));
        on_desktop_notification(&app, pane, "build", "done");
        settle();
        let toast = toast_of(&app, pane);
        assert!(
            toast
                .alert()
                .is_ancestor(&app.window_widget(wid).expect("window")),
            "shown in the pane's window"
        );
        assert!(
            !toast.texts()[0].starts_with("Window "),
            "{:?}",
            toast.texts()
        );
    }

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh a_newer_toast_for_a_pane_replaces_its_older_one"]
    fn a_newer_toast_for_a_pane_replaces_its_older_one() {
        let (app, wid, first) = seeded_app();
        let (_, pane) = with_background_tab(&app, wid, first);
        on_desktop_notification(&app, pane, "build", "a");
        settle();
        let older = toast_of(&app, pane);
        on_desktop_notification(&app, pane, "build", "b");
        // Held back by the one-per-second limit, then flushed by the timer.
        wait_for("the newer toast", || {
            app.attention()
                .toasts
                .borrow()
                .get(&pane)
                .is_some_and(|t| t.is_live() && t.texts().last().map(String::as_str) == Some("b"))
        });
        let newer = toast_of(&app, pane);
        assert!(!older.is_live(), "one live toast per pane");
        assert!(newer.is_live());
        assert_eq!(newer.texts().last().map(String::as_str), Some("b"));
        let (layer, _) = app
            .window_widget(wid)
            .expect("window")
            .toast_layer_and_overview();
        assert_eq!(layer.live().len(), 1);
    }

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh toasts_take_the_position_set_now_and_keep_theirs"]
    fn toasts_take_the_position_set_now_and_keep_theirs() {
        let (app, wid, first) = seeded_app();
        let (_, low) = with_background_tab(&app, wid, first);
        let (_, high) = with_background_tab(&app, wid, first);
        let set_position = |position| {
            let mut config = app.config();
            config.notifications.toast_position = position;
            app.set_config_for_test(config);
        };
        set_position(ToastPosition::BottomCenter);
        on_desktop_notification(&app, low, "build", "done");
        set_position(ToastPosition::TopCenter);
        on_desktop_notification(&app, high, "test", "done");
        settle();
        let (layer, _) = app
            .window_widget(wid)
            .expect("window")
            .toast_layer_and_overview();
        let bottom = layer
            .stack_at(ToastPosition::BottomCenter)
            .expect("a bottom stack");
        let top = layer
            .stack_at(ToastPosition::TopCenter)
            .expect("a top stack");
        assert!(
            toast_of(&app, low).alert().is_ancestor(&bottom),
            "the first keeps its place"
        );
        assert!(toast_of(&app, high).alert().is_ancestor(&top));
    }

    fn set_routing(app: &Application, routing: Routing) {
        let mut config = app.config();
        config.notifications.routing = routing;
        app.set_config_for_test(config);
    }

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh prefer_in_window_toasts_in_the_active_window_and_focus_withdraws_it"]
    fn prefer_in_window_toasts_in_the_active_window_and_focus_withdraws_it() {
        let (app, _w1, t1) = seeded_app();
        crate::cli_ops::open_window(&app, None);
        settle();
        let w2 = app.workspace().borrow().windows()[1].id;
        set_routing(&app, Routing::PreferInWindow);
        let sink = Rc::new(RecordingSink::default());
        sink.available.set(true);
        app.attention()
            .set_desktop_sink(sink.clone() as Rc<dyn DesktopSink>);
        let pane = app.tab_widget(t1).expect("tab").focused_pane();

        force_only_active(w2);
        on_desktop_notification(&app, pane, "build", "done");
        settle();
        let toast = toast_of(&app, pane);
        let second = app.window_widget(w2).expect("window 2");
        assert!(
            toast.alert().is_ancestor(&second),
            "shown where the user looks"
        );
        assert!(
            toast.texts()[0].starts_with("Window 1 · "),
            "{:?}",
            toast.texts()
        );
        assert!(sink.posted.borrow().is_empty(), "no desktop notification");
        assert_eq!(
            app.attention()
                .notifier
                .borrow()
                .pane_status(pane)
                .highlight,
            Some(AttentionKind::Notification),
            "the source window keeps the marks"
        );

        focus_pane_from_target(&app, &app.attention().focus_target(pane));
        settle();
        assert!(
            !toast.is_live(),
            "focusing the pane withdraws its toast in window 2"
        );
    }

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh system_only_uses_the_desktop_only_while_a_server_is_available"]
    fn system_only_uses_the_desktop_only_while_a_server_is_available() {
        let (app, wid, first) = seeded_app();
        let (_, a) = with_background_tab(&app, wid, first);
        let (_, b) = with_background_tab(&app, wid, first);
        set_routing(&app, Routing::SystemOnly);
        let sink = Rc::new(RecordingSink::default());
        app.attention()
            .set_desktop_sink(sink.clone() as Rc<dyn DesktopSink>);

        sink.available.set(true);
        on_desktop_notification(&app, a, "build", "done");
        settle();
        assert_eq!(sink.posted.borrow().len(), 1, "posted to the desktop");
        assert!(!live_toast(&app, a));

        sink.available.set(false);
        on_desktop_notification(&app, b, "build", "done");
        settle();
        assert_eq!(sink.posted.borrow().len(), 1, "nothing more posted");
        assert!(live_toast(&app, b), "no server: a toast");
    }
}
