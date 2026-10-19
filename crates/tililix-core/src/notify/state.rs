//! Per-pane attention state and the [`Notifier`] that drives it.

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use super::policy::{escalate, EventKind, Surfaces};
use super::rate::{Gate, RateLimiter};
use super::sanitize::{desktop_body, desktop_summary, sanitize, toast_label, Sanitized};
use super::{
    NotificationSettings, ProgressState, RouteInputs, SoundChoice, Visibility, VisibilityInputs,
};
use crate::{PaneId, WindowId};
use tililix_i18n::{gettext, ngettext_f};

/// Determinate and error progress with no update for this long is cleared.
pub const PROGRESS_TIMEOUT: Duration = Duration::from_secs(15);
/// At most one beep or flash per window in this interval.
pub const BELL_INTERVAL: Duration = Duration::from_millis(500);

/// Why a pane or tab wants attention. A notification outranks a bell.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum AttentionKind {
    Bell,
    Notification,
}

/// What the GTK layer reads about a pane when an event arrives.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PaneContext {
    pub window: WindowId,
    /// The window's 1-based position among open windows, in creation order.
    /// Names the source of a toast shown in another window.
    pub window_number: usize,
    pub inputs: VisibilityInputs,
    /// The global routing, and what it reads from the other windows.
    pub route: RouteInputs,
    /// From the pane's current profile.
    pub settings: NotificationSettings,
    /// See [`super::origin_label`]. Cleaned and bounded again before
    /// delivery, so a raw tab title cannot reach a toast or the desktop.
    pub label: String,
}

/// Which window shows a toast.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToastHost {
    /// The pane's own window, which is active.
    PaneWindow,
    /// The active Tililix window: the pane's window is inactive. The label
    /// then names the pane's window.
    ActiveWindow,
}

/// An in-window toast for a pane the user cannot see.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Toast {
    pub pane: PaneId,
    pub host: ToastHost,
    /// See [`super::toast_label`].
    pub label: String,
    /// `label` without the window prefix: what an [`ToastHost::ActiveWindow`]
    /// toast shows when it falls back to the pane's own window.
    pub source_label: String,
    pub title: String,
    pub body: String,
    /// The pane's notification sound, when its profile lets toasts play it.
    /// Never `Some(SoundChoice::None)`.
    pub sound: Option<SoundChoice>,
}

/// A desktop notification. `summary` is the program's title; `body` ends
/// with the origin (see [`super::desktop_body`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DesktopNotification {
    pub pane: PaneId,
    pub summary: String,
    pub body: String,
    /// The pane's notification sound at the time of the event.
    pub sound: SoundChoice,
}

/// One bell's sound and flash, already limited to one per window per
/// [`BELL_INTERVAL`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BellAlert {
    pub window: WindowId,
    pub pane: PaneId,
    /// The pane's bell sound, or `None` when this bell plays none. Never
    /// `Some(SoundChoice::None)`.
    pub sound: Option<SoundChoice>,
    pub flash: bool,
}

/// One effect for the GTK layer to apply.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Delivery {
    /// Play the bell's sound and/or flash its pane.
    Bell(BellAlert),
    /// Show this toast, dismissing the pane's previous one.
    Toast(Toast),
    /// Post this, replacing the pane's previous desktop notification.
    Desktop(DesktopNotification),
    WithdrawToast(PaneId),
    WithdrawDesktop(PaneId),
    /// The pane's [`PaneStatus`], and so its tab's [`TabStatus`], changed.
    Indicators(PaneId),
}

/// What one pane shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PaneStatus {
    pub highlight: Option<AttentionKind>,
    pub progress: Option<ProgressState>,
}

/// What one tab shows, derived from the panes it holds now.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct TabStatus {
    pub attention: Option<AttentionKind>,
    /// Notifications that marked the tab and have not been seen yet.
    pub unread: u32,
    /// Aggregate: any error, else the mean of determinate values, else
    /// paused, else indeterminate.
    pub progress: Option<ProgressState>,
}

impl TabStatus {
    /// The attention tooltip, in the session language: `{n} unread
    /// notification(s)` or `Bell`.
    pub fn tooltip(&self) -> Option<String> {
        match (self.unread, self.attention) {
            // Translators: [tooltip] Tab bar › Tab indicator. The tab's program rang the bell. Max 40 chars.
            (0, Some(AttentionKind::Bell)) => Some(gettext("Bell")),
            (0, _) => None,
            (n, _) => Some(ngettext_f(
                // Translators: [tooltip] Tab bar › Tab indicator. Why the tab is marked. {n}: number of unread notifications, e.g. `3`. Max 40 chars.
                "{n} unread notification",
                "{n} unread notifications",
                n,
                &[("n", &n)],
            )),
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct ProgressEntry {
    state: ProgressState,
    /// `None` for states that persist until removed.
    expires: Option<Instant>,
}

#[derive(Debug, Default)]
struct PaneState {
    highlight: Option<AttentionKind>,
    tab_attention: Option<AttentionKind>,
    unread: u32,
    progress: Option<ProgressEntry>,
    rate: RateLimiter,
    toast_live: bool,
    desktop_live: bool,
}

impl PaneState {
    /// Applies the in-app marks of `surfaces`. Returns whether anything changed.
    fn mark(&mut self, surfaces: Surfaces, kind: AttentionKind) -> bool {
        let before = (self.highlight, self.tab_attention, self.unread);
        if surfaces.contains(Surfaces::HIGHLIGHT) {
            self.highlight = self.highlight.max(Some(kind));
        }
        if surfaces.contains(Surfaces::TAB_ATTENTION) {
            self.tab_attention = self.tab_attention.max(Some(kind));
            if kind == AttentionKind::Notification {
                self.unread = self.unread.saturating_add(1);
            }
        }
        before != (self.highlight, self.tab_attention, self.unread)
    }

    /// Clears the marks of `only` (or every kind when `None`). Returns
    /// whether anything changed.
    fn clear_marks(&mut self, only: Option<AttentionKind>) -> bool {
        let before = (self.highlight, self.tab_attention, self.unread);
        let hit = |mark: Option<AttentionKind>| mark.is_some() && (only.is_none() || mark == only);
        if hit(self.highlight) {
            self.highlight = None;
        }
        if hit(self.tab_attention) {
            self.tab_attention = None;
        }
        if only.is_none() || only == Some(AttentionKind::Notification) {
            self.unread = 0;
        }
        before != (self.highlight, self.tab_attention, self.unread)
    }

    /// Withdraws whatever toast and desktop notification are live.
    fn withdraw(&mut self, pane: PaneId, out: &mut Vec<Delivery>) {
        if std::mem::take(&mut self.toast_live) {
            out.push(Delivery::WithdrawToast(pane));
        }
        if std::mem::take(&mut self.desktop_live) {
            out.push(Delivery::WithdrawDesktop(pane));
        }
    }

    /// Emits the toast and desktop parts of `surfaces` for `event`.
    fn post(
        &mut self,
        pane: PaneId,
        surfaces: Surfaces,
        ctx: &PaneContext,
        event: &Sanitized,
        out: &mut Vec<Delivery>,
    ) {
        if surfaces.contains(Surfaces::TOAST) {
            let host = if ctx.inputs.visibility() == Visibility::WindowInactive {
                ToastHost::ActiveWindow
            } else {
                ToastHost::PaneWindow
            };
            let window = (host == ToastHost::ActiveWindow).then_some(ctx.window_number);
            self.toast_live = true;
            out.push(Delivery::Toast(Toast {
                pane,
                host,
                label: toast_label(&ctx.label, window),
                source_label: toast_label(&ctx.label, None),
                title: event.title.clone(),
                body: event.body.clone(),
                sound: (ctx.settings.in_window_sound && ctx.settings.sound != SoundChoice::None)
                    .then(|| ctx.settings.sound.clone()),
            }));
        }
        if surfaces.contains(Surfaces::DESKTOP) {
            self.desktop_live = true;
            out.push(Delivery::Desktop(DesktopNotification {
                pane,
                summary: desktop_summary(&event.title),
                body: desktop_body(&event.body, &ctx.label),
                sound: ctx.settings.sound.clone(),
            }));
        }
    }
}

/// All panes' attention state. Every method is pure: time comes in as
/// `now`, and effects go out as [`Delivery`] values.
#[derive(Debug, Default)]
pub struct Notifier {
    panes: HashMap<PaneId, PaneState>,
    /// Only windows that alerted within the last [`BELL_INTERVAL`]: older
    /// entries are pruned on every bell, so closed windows are not kept.
    last_alert: HashMap<WindowId, Instant>,
}

impl Notifier {
    /// No pane tracked, no bell recorded.
    pub fn new() -> Self {
        Self::default()
    }

    /// An OSC 9/777 notification from `pane`. Sanitises, escalates, dedupes,
    /// and rate-limits toast and desktop deliveries (a suppressed event still
    /// updates the indicators).
    pub fn on_notification(
        &mut self,
        pane: PaneId,
        ctx: &PaneContext,
        title: &str,
        body: &str,
        now: Instant,
    ) -> Vec<Delivery> {
        let surfaces = escalate(
            EventKind::Notification,
            ctx.inputs.visibility(),
            ctx.inputs.tab_selected,
            &ctx.settings,
            ctx.route,
        );
        if surfaces.is_empty() {
            return Vec::new();
        }
        let Some(event) = sanitize(title, body) else {
            return Vec::new();
        };
        let state = self.panes.entry(pane).or_default();
        if !state.rate.accept(&event, now) {
            return Vec::new();
        }
        let mut out = Vec::new();
        if state.mark(surfaces, AttentionKind::Notification) {
            out.push(Delivery::Indicators(pane));
        }
        let posted = surfaces & (Surfaces::TOAST | Surfaces::DESKTOP);
        if !posted.is_empty() && state.rate.gate(&event, now) == Gate::Now {
            state.post(pane, posted, ctx, &event, &mut out);
        }
        out
    }

    /// A bell from `pane`. Its sound and flash are limited per window; its
    /// marks are not.
    pub fn on_bell(&mut self, pane: PaneId, ctx: &PaneContext, now: Instant) -> Vec<Delivery> {
        let surfaces = escalate(
            EventKind::Bell,
            ctx.inputs.visibility(),
            ctx.inputs.tab_selected,
            &ctx.settings,
            ctx.route,
        );
        if surfaces.is_empty() {
            return Vec::new();
        }
        let mut out = Vec::new();
        let sound = surfaces.contains(Surfaces::SOUND);
        let flash = surfaces.contains(Surfaces::FLASH);
        if (sound || flash) && self.alert_allowed(ctx.window, now) {
            out.push(Delivery::Bell(BellAlert {
                window: ctx.window,
                pane,
                sound: sound.then(|| ctx.settings.bell.sound.clone()),
                flash,
            }));
        }
        if self
            .panes
            .entry(pane)
            .or_default()
            .mark(surfaces, AttentionKind::Bell)
        {
            out.push(Delivery::Indicators(pane));
        }
        out
    }

    /// An OSC 9;4 report from `pane`. Updates the pane's indicator only.
    pub fn on_progress(
        &mut self,
        pane: PaneId,
        settings: &NotificationSettings,
        state: ProgressState,
        now: Instant,
    ) -> Vec<Delivery> {
        let entry = match state {
            _ if !settings.progress => None,
            ProgressState::Remove => None,
            ProgressState::Set(_) | ProgressState::Error(_) => Some(ProgressEntry {
                state,
                expires: Some(now + PROGRESS_TIMEOUT),
            }),
            ProgressState::Indeterminate | ProgressState::Paused(_) => Some(ProgressEntry {
                state,
                expires: None,
            }),
        };
        if entry.is_none() && !self.panes.contains_key(&pane) {
            return Vec::new();
        }
        let pane_state = self.panes.entry(pane).or_default();
        let changed = pane_state.progress.map(|p| p.state) != entry.map(|e| e.state);
        pane_state.progress = entry;
        if changed {
            vec![Delivery::Indicators(pane)]
        } else {
            Vec::new()
        }
    }

    /// `pane` became `Focused`: clears its marks, cancels its pending flush,
    /// and withdraws its toast and desktop notification. Progress stays.
    pub fn on_focused(&mut self, pane: PaneId) -> Vec<Delivery> {
        let Some(state) = self.panes.get_mut(&pane) else {
            return Vec::new();
        };
        let mut out = Vec::new();
        state.rate.cancel();
        state.withdraw(pane, &mut out);
        if state.clear_marks(None) {
            out.push(Delivery::Indicators(pane));
        }
        out
    }

    /// Re-reads `pane`'s profile switches. Notifications switched off lose
    /// their indicators, pending flush and live toast or notification; a bell
    /// indicator switched off loses the bell marks; progress switched off is
    /// cleared.
    pub fn apply_settings(
        &mut self,
        pane: PaneId,
        settings: &NotificationSettings,
    ) -> Vec<Delivery> {
        let Some(state) = self.panes.get_mut(&pane) else {
            return Vec::new();
        };
        let mut out = Vec::new();
        let mut changed = false;
        if !settings.desktop {
            state.rate.cancel();
            state.withdraw(pane, &mut out);
            changed |= state.clear_marks(Some(AttentionKind::Notification));
        }
        if !settings.bell.indicator {
            changed |= state.clear_marks(Some(AttentionKind::Bell));
        }
        if !settings.progress && state.progress.take().is_some() {
            changed = true;
        }
        if changed {
            out.push(Delivery::Indicators(pane));
        }
        out
    }

    /// Drops the state of every pane not in `live` (closed panes) and
    /// withdraws what they had posted.
    pub fn retain(&mut self, live: &[PaneId]) -> Vec<Delivery> {
        let live: HashSet<PaneId> = live.iter().copied().collect();
        let mut out = Vec::new();
        self.panes.retain(|pane, state| {
            if live.contains(pane) {
                return true;
            }
            state.withdraw(*pane, &mut out);
            false
        });
        out
    }

    /// Runs whatever is due at `now`: progress expiry, and trailing-edge
    /// flushes. A flush is re-escalated with the pane's context now, from
    /// `context`. A pane with no context (gone from the view) is skipped.
    pub fn poll(
        &mut self,
        now: Instant,
        mut context: impl FnMut(PaneId) -> Option<PaneContext>,
    ) -> Vec<Delivery> {
        let mut out = Vec::new();
        for (&pane, state) in &mut self.panes {
            if state
                .progress
                .is_some_and(|p| p.expires.is_some_and(|at| at <= now))
            {
                state.progress = None;
                out.push(Delivery::Indicators(pane));
            }
            let Some(event) = state.rate.take_due(now) else {
                continue;
            };
            let Some(ctx) = context(pane) else {
                continue;
            };
            let surfaces = escalate(
                EventKind::Notification,
                ctx.inputs.visibility(),
                ctx.inputs.tab_selected,
                &ctx.settings,
                ctx.route,
            ) & (Surfaces::TOAST | Surfaces::DESKTOP);
            state.post(pane, surfaces, &ctx, &event, &mut out);
        }
        out
    }

    /// The earliest instant [`Self::poll`] has work to do, if any.
    pub fn next_deadline(&self) -> Option<Instant> {
        self.panes
            .values()
            .flat_map(|s| [s.rate.deadline(), s.progress.and_then(|p| p.expires)])
            .flatten()
            .min()
    }

    /// Every pane with state, in no particular order.
    pub fn tracked_panes(&self) -> Vec<PaneId> {
        self.panes.keys().copied().collect()
    }

    /// Default (nothing shown) for an untracked pane.
    pub fn pane_status(&self, pane: PaneId) -> PaneStatus {
        self.panes
            .get(&pane)
            .map_or_else(PaneStatus::default, |s| PaneStatus {
                highlight: s.highlight,
                progress: s.progress.map(|p| p.state),
            })
    }

    /// The status of a tab holding `panes` now. Pass the current pane list,
    /// so the status follows panes across tabs.
    pub fn tab_status(&self, panes: impl IntoIterator<Item = PaneId>) -> TabStatus {
        let mut status = TabStatus::default();
        let mut progress = Vec::new();
        for pane in panes {
            let Some(state) = self.panes.get(&pane) else {
                continue;
            };
            status.attention = status.attention.max(state.tab_attention);
            status.unread = status.unread.saturating_add(state.unread);
            if let Some(entry) = state.progress {
                progress.push(entry.state);
            }
        }
        status.progress = aggregate_progress(&progress);
        status
    }

    /// Records a bell sound or flash for `window` unless one happened less
    /// than [`BELL_INTERVAL`] ago.
    fn alert_allowed(&mut self, window: WindowId, now: Instant) -> bool {
        self.last_alert
            .retain(|_, last| now.saturating_duration_since(*last) < BELL_INTERVAL);
        match self.last_alert.get(&window) {
            Some(&last) if now.saturating_duration_since(last) < BELL_INTERVAL => false,
            _ => {
                self.last_alert.insert(window, now);
                true
            }
        }
    }
}

/// See [`TabStatus::progress`].
fn aggregate_progress(states: &[ProgressState]) -> Option<ProgressState> {
    if states.is_empty() {
        return None;
    }
    if let Some(error) = states.iter().find(|s| matches!(s, ProgressState::Error(_))) {
        return Some(*error);
    }
    let set: Vec<u32> = states
        .iter()
        .filter_map(|s| match s {
            ProgressState::Set(p) => Some(u32::from(*p)),
            _ => None,
        })
        .collect();
    if !set.is_empty() {
        let mean = set.iter().sum::<u32>() / set.len() as u32;
        return Some(ProgressState::Set(mean.min(100) as u8));
    }
    if let Some(paused) = states
        .iter()
        .find(|s| matches!(s, ProgressState::Paused(_)))
    {
        return Some(*paused);
    }
    Some(ProgressState::Indeterminate)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::notify::{
        BellSettings, NotificationSettings, RouteInputs, Routing, VisibilityInputs,
    };
    use uuid::Uuid;

    #[test]
    fn tooltip_counts_with_the_english_plural() {
        let one = TabStatus {
            unread: 1,
            ..TabStatus::default()
        };
        assert_eq!(one.tooltip().as_deref(), Some("1 unread notification"));
        let two = TabStatus {
            unread: 2,
            ..TabStatus::default()
        };
        assert_eq!(two.tooltip().as_deref(), Some("2 unread notifications"));
    }

    fn pane(n: u128) -> PaneId {
        PaneId(Uuid::from_u128(n))
    }

    fn win(n: u128) -> WindowId {
        WindowId(Uuid::from_u128(1_000 + n))
    }

    fn ms(v: u64) -> Duration {
        Duration::from_millis(v)
    }

    fn focused() -> VisibilityInputs {
        VisibilityInputs {
            window_active: true,
            tab_selected: true,
            pane_focused: true,
            ..Default::default()
        }
    }

    fn visible_unfocused() -> VisibilityInputs {
        VisibilityInputs {
            window_active: true,
            tab_selected: true,
            ..Default::default()
        }
    }

    fn background() -> VisibilityInputs {
        VisibilityInputs {
            window_active: true,
            ..Default::default()
        }
    }

    fn inactive(tab_selected: bool) -> VisibilityInputs {
        VisibilityInputs {
            tab_selected,
            ..Default::default()
        }
    }

    fn ctx(inputs: VisibilityInputs) -> PaneContext {
        ctx_in(win(1), inputs, NotificationSettings::default())
    }

    fn ctx_in(
        window: WindowId,
        inputs: VisibilityInputs,
        settings: NotificationSettings,
    ) -> PaneContext {
        PaneContext {
            window,
            window_number: 1,
            inputs,
            route: RouteInputs::default(),
            settings,
            label: "build".to_owned(),
        }
    }

    fn toast(p: PaneId, title: &str) -> Delivery {
        Delivery::Toast(Toast {
            pane: p,
            host: ToastHost::PaneWindow,
            label: "build".into(),
            source_label: "build".into(),
            title: title.into(),
            body: String::new(),
            sound: Some(SoundChoice::Theme(
                crate::notify::sound_theme::EVENT_ID.to_owned(),
            )),
        })
    }

    fn toasts(out: &[Delivery]) -> Vec<&Delivery> {
        out.iter()
            .filter(|d| matches!(d, Delivery::Toast(_)))
            .collect()
    }

    /// `inputs` from the second window, routed by `route`.
    fn routed(inputs: VisibilityInputs, route: RouteInputs) -> PaneContext {
        PaneContext {
            window_number: 2,
            route,
            ..ctx(inputs)
        }
    }

    fn prefer_in_window() -> RouteInputs {
        RouteInputs {
            routing: Routing::PreferInWindow,
            other_window_active: true,
            ..Default::default()
        }
    }

    #[test]
    fn prefer_in_window_toasts_in_the_active_window_under_the_source_windows_name() {
        let (mut n, p) = (Notifier::new(), pane(1));
        let out = n.on_notification(
            p,
            &routed(inactive(true), prefer_in_window()),
            "done",
            "",
            Instant::now(),
        );
        assert!(out.contains(&Delivery::Toast(Toast {
            pane: p,
            host: ToastHost::ActiveWindow,
            label: "Window 2 · build".into(),
            source_label: "build".into(),
            title: "done".into(),
            body: String::new(),
            sound: Some(SoundChoice::Theme(
                crate::notify::sound_theme::EVENT_ID.to_owned(),
            )),
        })));
        assert!(!out.iter().any(|d| matches!(d, Delivery::Desktop(_))));
        assert_eq!(
            n.pane_status(p).highlight,
            Some(AttentionKind::Notification)
        );
        assert!(
            n.on_focused(p).contains(&Delivery::WithdrawToast(p)),
            "focusing the pane withdraws its toast wherever it is"
        );
    }

    #[test]
    fn system_only_sends_a_background_tab_to_the_desktop_only_with_a_server() {
        let mut route = RouteInputs {
            routing: Routing::SystemOnly,
            server: true,
            ..Default::default()
        };
        let mut n = Notifier::new();
        let out = n.on_notification(
            pane(1),
            &routed(background(), route),
            "done",
            "",
            Instant::now(),
        );
        assert!(toasts(&out).is_empty());
        assert!(out.iter().any(|d| matches!(d, Delivery::Desktop(_))));
        route.server = false;
        let out = n.on_notification(
            pane(2),
            &routed(background(), route),
            "done",
            "",
            Instant::now(),
        );
        assert_eq!(toasts(&out).len(), 1, "no server: the toast stays");
    }

    #[test]
    fn system_only_with_nowhere_to_post_only_marks() {
        let route = RouteInputs {
            routing: Routing::SystemOnly,
            ..Default::default()
        };
        let (mut n, p) = (Notifier::new(), pane(1));
        let out = n.on_notification(
            p,
            &routed(inactive(false), route),
            "done",
            "",
            Instant::now(),
        );
        assert_eq!(out, vec![Delivery::Indicators(p)]);
        let tab = n.tab_status([p]);
        assert_eq!(
            (tab.attention, tab.unread),
            (Some(AttentionKind::Notification), 1)
        );
        assert_eq!(
            n.pane_status(p).highlight,
            Some(AttentionKind::Notification)
        );
    }

    #[test]
    fn the_trailing_flush_is_routed_as_things_stand_then() {
        let (mut n, p, t0) = (Notifier::new(), pane(1), Instant::now());
        n.on_notification(p, &ctx(background()), "a", "", t0);
        n.on_notification(p, &ctx(background()), "b", "", t0 + ms(300));
        let out = n.poll(t0 + ms(1_000), |_| {
            Some(routed(inactive(true), prefer_in_window()))
        });
        assert!(out.iter().any(|d| matches!(d,
            Delivery::Toast(t) if t.host == ToastHost::ActiveWindow && t.title == "b")));
    }

    #[test]
    fn a_background_notification_toasts_and_marks_the_tab() {
        let (mut n, p, t0) = (Notifier::new(), pane(1), Instant::now());
        let out = n.on_notification(p, &ctx(background()), "done", "", t0);
        assert!(out.contains(&toast(p, "done")));
        assert!(out.contains(&Delivery::Indicators(p)));
        let tab = n.tab_status([p]);
        assert_eq!(
            (tab.attention, tab.unread),
            (Some(AttentionKind::Notification), 1)
        );
        assert_eq!(
            n.pane_status(p).highlight,
            None,
            "a background tab marks the tab, not the pane"
        );
    }

    #[test]
    fn a_desktop_post_carries_the_panes_sound_choice() {
        let settings = NotificationSettings {
            sound: SoundChoice::None,
            ..Default::default()
        };
        let mut n = Notifier::new();
        let out = n.on_notification(
            pane(1),
            &ctx_in(win(1), inactive(true), settings),
            "done",
            "",
            Instant::now(),
        );
        let Some(Delivery::Desktop(d)) = out.iter().find(|d| matches!(d, Delivery::Desktop(_)))
        else {
            panic!("no desktop: {out:?}");
        };
        assert_eq!(d.sound, SoundChoice::None);
    }

    #[test]
    fn an_inactive_window_posts_and_highlights() {
        let (mut n, p, t0) = (Notifier::new(), pane(1), Instant::now());
        let out = n.on_notification(p, &ctx(inactive(true)), "done", "ok", t0);
        assert!(out.contains(&Delivery::Desktop(DesktopNotification {
            pane: p,
            summary: "done".into(),
            body: "ok · build".into(),
            sound: SoundChoice::Theme(crate::notify::sound_theme::EVENT_ID.to_owned()),
        })));
        assert_eq!(
            n.pane_status(p).highlight,
            Some(AttentionKind::Notification)
        );
        assert_eq!(
            n.tab_status([p]).attention,
            None,
            "its tab is the selected one"
        );

        let q = pane(2);
        n.on_notification(q, &ctx(inactive(false)), "done", "", t0);
        assert_eq!(
            n.tab_status([q]).attention,
            Some(AttentionKind::Notification)
        );
    }

    #[test]
    fn a_focused_pane_gets_nothing_and_keeps_no_state() {
        let mut n = Notifier::new();
        assert!(n
            .on_notification(pane(1), &ctx(focused()), "done", "", Instant::now())
            .is_empty());
        assert!(n.tracked_panes().is_empty());
    }

    #[test]
    fn a_visible_unfocused_pane_is_only_highlighted() {
        let (mut n, p) = (Notifier::new(), pane(1));
        let out = n.on_notification(p, &ctx(visible_unfocused()), "done", "", Instant::now());
        assert_eq!(out, vec![Delivery::Indicators(p)]);
        assert_eq!(
            n.pane_status(p).highlight,
            Some(AttentionKind::Notification)
        );
    }

    #[test]
    fn notifications_switched_off_are_ignored() {
        let settings = NotificationSettings {
            desktop: false,
            ..Default::default()
        };
        let mut n = Notifier::new();
        let out = n.on_notification(
            pane(1),
            &ctx_in(win(1), background(), settings),
            "x",
            "",
            Instant::now(),
        );
        assert!(out.is_empty());
    }

    #[test]
    fn text_that_sanitises_to_nothing_is_dropped() {
        let mut n = Notifier::new();
        assert!(n
            .on_notification(
                pane(1),
                &ctx(background()),
                "\u{200e}",
                "\u{7}",
                Instant::now()
            )
            .is_empty());
    }

    #[test]
    fn a_burst_flushes_its_last_event_on_the_trailing_edge() {
        let (mut n, p, t0) = (Notifier::new(), pane(1), Instant::now());
        n.on_notification(p, &ctx(background()), "a", "", t0);
        let out = n.on_notification(p, &ctx(background()), "b", "", t0 + ms(300));
        assert!(toasts(&out).is_empty(), "suppressed");
        assert!(
            out.contains(&Delivery::Indicators(p)),
            "suppressed events still update indicators"
        );
        n.on_notification(p, &ctx(background()), "c", "", t0 + ms(600));
        assert_eq!(n.tab_status([p]).unread, 3);
        assert_eq!(n.next_deadline(), Some(t0 + ms(1_000)));
        assert!(n.poll(t0 + ms(999), |_| Some(ctx(background()))).is_empty());
        let out = n.poll(t0 + ms(1_000), |_| Some(ctx(background())));
        assert_eq!(
            toasts(&out),
            vec![&toast(p, "c")],
            "only the last one, b was superseded"
        );
        assert_eq!(n.next_deadline(), None);
    }

    #[test]
    fn the_flush_re_escalates_with_the_current_visibility() {
        let (mut n, p, t0) = (Notifier::new(), pane(1), Instant::now());
        n.on_notification(p, &ctx(background()), "a", "", t0);
        n.on_notification(p, &ctx(background()), "b", "", t0 + ms(300));
        let out = n.poll(t0 + ms(1_000), |_| Some(ctx(inactive(false))));
        assert!(toasts(&out).is_empty());
        assert!(out
            .iter()
            .any(|d| matches!(d, Delivery::Desktop(dn) if dn.summary == "b")));
    }

    #[test]
    fn focusing_withdraws_and_cancels_the_pending_flush() {
        let (mut n, p, t0) = (Notifier::new(), pane(1), Instant::now());
        n.on_notification(p, &ctx(background()), "a", "", t0);
        n.on_notification(p, &ctx(background()), "b", "", t0 + ms(300));
        let out = n.on_focused(p);
        assert!(out.contains(&Delivery::WithdrawToast(p)));
        assert!(out.contains(&Delivery::Indicators(p)));
        assert_eq!(n.tab_status([p]), TabStatus::default());
        assert_eq!(n.next_deadline(), None);
        assert!(n
            .poll(t0 + ms(1_000), |_| Some(ctx(background())))
            .is_empty());
        assert!(n.on_focused(p).is_empty(), "nothing left to clear");
    }

    #[test]
    fn focusing_withdraws_a_desktop_notification() {
        let (mut n, p) = (Notifier::new(), pane(1));
        n.on_notification(p, &ctx(inactive(true)), "a", "", Instant::now());
        assert!(n.on_focused(p).contains(&Delivery::WithdrawDesktop(p)));
    }

    #[test]
    fn a_duplicate_within_five_seconds_is_dropped_entirely() {
        let (mut n, p, t0) = (Notifier::new(), pane(1), Instant::now());
        n.on_notification(p, &ctx(background()), "a", "", t0);
        assert!(n
            .on_notification(p, &ctx(background()), "a", "", t0 + ms(2_000))
            .is_empty());
        assert_eq!(n.tab_status([p]).unread, 1);
        let out = n.on_notification(p, &ctx(background()), "a", "", t0 + ms(5_000));
        assert_eq!(toasts(&out), vec![&toast(p, "a")]);
    }

    fn rang(out: &[Delivery]) -> bool {
        out.iter().any(|d| matches!(d, Delivery::Bell(_)))
    }

    #[test]
    fn bells_ring_at_most_once_per_window_per_interval() {
        let (mut n, t0) = (Notifier::new(), Instant::now());
        let w1 = ctx_in(win(1), focused(), NotificationSettings::default());
        let w2 = ctx_in(win(2), focused(), NotificationSettings::default());
        assert_eq!(
            n.on_bell(pane(1), &w1, t0),
            vec![Delivery::Bell(BellAlert {
                window: win(1),
                pane: pane(1),
                sound: Some(SoundChoice::DesktopBell),
                flash: true,
            })]
        );
        assert!(!rang(&n.on_bell(pane(2), &w1, t0 + ms(100))), "same window");
        assert!(
            rang(&n.on_bell(pane(3), &w2, t0 + ms(100))),
            "another window"
        );
        assert!(rang(&n.on_bell(pane(1), &w1, t0 + BELL_INTERVAL)));
    }

    #[test]
    fn a_bell_in_a_background_tab_sounds_and_marks_the_tab_without_flashing() {
        let settings = NotificationSettings {
            bell: BellSettings {
                flash: true,
                ..Default::default()
            },
            ..Default::default()
        };
        let (mut n, p) = (Notifier::new(), pane(1));
        let out = n.on_bell(p, &ctx_in(win(1), background(), settings), Instant::now());
        assert_eq!(
            out,
            vec![
                Delivery::Bell(BellAlert {
                    window: win(1),
                    pane: p,
                    sound: Some(SoundChoice::DesktopBell),
                    flash: false,
                }),
                Delivery::Indicators(p),
            ]
        );
        let tab = n.tab_status([p]);
        assert_eq!(tab.attention, Some(AttentionKind::Bell));
        assert_eq!(tab.tooltip().as_deref(), Some("Bell"));
    }

    #[test]
    fn a_bell_without_indicator_rings_but_marks_nothing() {
        let settings = NotificationSettings {
            bell: BellSettings {
                indicator: false,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut n = Notifier::new();
        let out = n.on_bell(
            pane(1),
            &ctx_in(win(1), inactive(false), settings),
            Instant::now(),
        );
        assert!(rang(&out));
        assert!(!out.contains(&Delivery::Indicators(pane(1))));
        assert_eq!(n.tab_status([pane(1)]).attention, None);
    }

    #[test]
    fn a_bell_with_everything_off_does_nothing() {
        let settings = NotificationSettings {
            bell: BellSettings {
                sound: SoundChoice::None,
                flash: false,
                indicator: false,
            },
            ..Default::default()
        };
        let mut n = Notifier::new();
        assert!(n
            .on_bell(
                pane(1),
                &ctx_in(win(1), inactive(false), settings),
                Instant::now()
            )
            .is_empty());
    }

    #[test]
    fn a_notification_outranks_a_bell() {
        let (mut n, p, t0) = (Notifier::new(), pane(1), Instant::now());
        n.on_bell(p, &ctx(visible_unfocused()), t0);
        n.on_notification(p, &ctx(visible_unfocused()), "a", "", t0);
        n.on_bell(p, &ctx(visible_unfocused()), t0 + ms(600));
        assert_eq!(
            n.pane_status(p).highlight,
            Some(AttentionKind::Notification)
        );
    }

    #[test]
    fn determinate_progress_expires_after_fifteen_seconds() {
        let (mut n, p, t0) = (Notifier::new(), pane(1), Instant::now());
        let on = NotificationSettings::default();
        assert_eq!(
            n.on_progress(p, &on, ProgressState::Set(40), t0),
            vec![Delivery::Indicators(p)]
        );
        assert_eq!(n.pane_status(p).progress, Some(ProgressState::Set(40)));
        assert_eq!(n.next_deadline(), Some(t0 + PROGRESS_TIMEOUT));
        n.on_progress(p, &on, ProgressState::Set(50), t0 + ms(10_000));
        assert!(
            n.poll(t0 + PROGRESS_TIMEOUT, |_| None).is_empty(),
            "the update reset the clock"
        );
        let out = n.poll(t0 + ms(10_000) + PROGRESS_TIMEOUT, |_| None);
        assert_eq!(out, vec![Delivery::Indicators(p)]);
        assert_eq!(n.pane_status(p).progress, None);
    }

    #[test]
    fn indeterminate_and_paused_progress_persist_until_removed() {
        let (mut n, t0) = (Notifier::new(), Instant::now());
        let on = NotificationSettings::default();
        n.on_progress(pane(1), &on, ProgressState::Indeterminate, t0);
        n.on_progress(pane(2), &on, ProgressState::Paused(Some(30)), t0);
        assert_eq!(n.next_deadline(), None);
        assert!(n.poll(t0 + ms(600_000), |_| None).is_empty());
        n.on_progress(pane(1), &on, ProgressState::Remove, t0);
        assert_eq!(n.pane_status(pane(1)).progress, None);
        assert_eq!(
            n.pane_status(pane(2)).progress,
            Some(ProgressState::Paused(Some(30)))
        );
    }

    #[test]
    fn progress_switched_off_is_ignored_and_cleared() {
        let (mut n, p, t0) = (Notifier::new(), pane(1), Instant::now());
        let off = NotificationSettings {
            progress: false,
            ..Default::default()
        };
        assert!(n
            .on_progress(p, &off, ProgressState::Set(10), t0)
            .is_empty());
        n.on_progress(
            p,
            &NotificationSettings::default(),
            ProgressState::Set(10),
            t0,
        );
        assert_eq!(
            n.on_progress(p, &off, ProgressState::Set(20), t0),
            vec![Delivery::Indicators(p)]
        );
        assert_eq!(n.pane_status(p).progress, None);
    }

    #[test]
    fn settings_changes_clear_the_matching_indicators() {
        let (mut n, p, t0) = (Notifier::new(), pane(1), Instant::now());
        n.on_notification(p, &ctx(background()), "a", "", t0);
        n.on_progress(
            p,
            &NotificationSettings::default(),
            ProgressState::Set(5),
            t0,
        );
        let no_desktop = NotificationSettings {
            desktop: false,
            ..Default::default()
        };
        let out = n.apply_settings(p, &no_desktop);
        assert!(out.contains(&Delivery::WithdrawToast(p)));
        assert!(out.contains(&Delivery::Indicators(p)));
        assert_eq!(n.tab_status([p]).attention, None);
        assert_eq!(
            n.pane_status(p).progress,
            Some(ProgressState::Set(5)),
            "progress is its own switch"
        );
        let no_progress = NotificationSettings {
            progress: false,
            ..Default::default()
        };
        assert_eq!(
            n.apply_settings(p, &no_progress),
            vec![Delivery::Indicators(p)]
        );
        assert!(n.apply_settings(p, &no_progress).is_empty(), "idempotent");

        let q = pane(2);
        n.on_bell(q, &ctx(background()), t0);
        let silent = NotificationSettings {
            bell: BellSettings {
                indicator: false,
                ..Default::default()
            },
            ..Default::default()
        };
        n.apply_settings(q, &silent);
        assert_eq!(n.tab_status([q]).attention, None);
    }

    #[test]
    fn closing_a_pane_drops_its_state_and_withdraws() {
        let (mut n, t0) = (Notifier::new(), Instant::now());
        n.on_notification(pane(1), &ctx(background()), "a", "", t0);
        n.on_notification(pane(2), &ctx(inactive(true)), "b", "", t0);
        let out = n.retain(&[pane(2)]);
        assert_eq!(out, vec![Delivery::WithdrawToast(pane(1))]);
        assert_eq!(n.tracked_panes(), vec![pane(2)]);
    }

    #[test]
    fn state_follows_a_pane_into_another_tab() {
        let (mut n, t0) = (Notifier::new(), Instant::now());
        n.on_notification(pane(1), &ctx(background()), "a", "", t0);
        assert_eq!(n.tab_status([pane(1), pane(2)]).unread, 1);
        // The pane moves: its old tab keeps pane 2, its new tab holds 3 and 1.
        assert_eq!(n.tab_status([pane(2)]), TabStatus::default());
        assert_eq!(n.tab_status([pane(3), pane(1)]).unread, 1);
    }

    #[test]
    fn tab_status_sums_and_aggregates() {
        let (mut n, t0) = (Notifier::new(), Instant::now());
        let on = NotificationSettings::default();
        n.on_notification(pane(1), &ctx(background()), "a", "", t0);
        n.on_notification(pane(2), &ctx(background()), "b", "", t0);
        let tab = n.tab_status([pane(1), pane(2)]);
        assert_eq!(tab.unread, 2);
        assert_eq!(tab.tooltip().as_deref(), Some("2 unread notifications"));
        assert_eq!(
            n.tab_status([pane(1)]).tooltip().as_deref(),
            Some("1 unread notification")
        );

        n.on_progress(pane(3), &on, ProgressState::Set(20), t0);
        n.on_progress(pane(4), &on, ProgressState::Set(60), t0);
        n.on_progress(pane(5), &on, ProgressState::Paused(None), t0);
        assert_eq!(
            n.tab_status([pane(3), pane(4), pane(5)]).progress,
            Some(ProgressState::Set(40))
        );
        assert_eq!(
            n.tab_status([pane(5)]).progress,
            Some(ProgressState::Paused(None))
        );
        n.on_progress(pane(6), &on, ProgressState::Error(Some(70)), t0);
        assert_eq!(
            n.tab_status([pane(3), pane(6)]).progress,
            Some(ProgressState::Error(Some(70)))
        );
        n.on_progress(pane(7), &on, ProgressState::Indeterminate, t0);
        assert_eq!(
            n.tab_status([pane(7)]).progress,
            Some(ProgressState::Indeterminate)
        );
        assert_eq!(TabStatus::default().tooltip(), None);
    }

    #[test]
    fn the_bell_limiter_forgets_windows_once_their_interval_is_over() {
        let (mut n, t0) = (Notifier::new(), Instant::now());
        for w in 0..100 {
            n.on_bell(
                pane(1),
                &ctx_in(win(w), focused(), NotificationSettings::default()),
                t0,
            );
        }
        n.on_bell(
            pane(1),
            &ctx_in(win(500), focused(), NotificationSettings::default()),
            t0 + BELL_INTERVAL,
        );
        assert_eq!(
            n.last_alert.len(),
            1,
            "closed or quiet windows are not kept"
        );
    }

    #[test]
    fn an_unsanitised_label_is_cleaned_before_delivery() {
        let mut n = Notifier::new();
        let mut bad = ctx(background());
        bad.label = format!("evil\u{202e}\n{}", "x".repeat(1 << 16));
        let out = n.on_notification(pane(1), &bad, "a", "", Instant::now());
        let Some(Delivery::Toast(t)) = out.iter().find(|d| matches!(d, Delivery::Toast(_))) else {
            panic!("no toast: {out:?}");
        };
        assert!(t.label.starts_with("evil x"));
        assert!(t.label.len() <= crate::notify::MAX_LABEL_BYTES);
        bad.inputs = inactive(true);
        let out = n.on_notification(pane(2), &bad, "a", "", Instant::now());
        let Some(Delivery::Desktop(d)) = out.iter().find(|d| matches!(d, Delivery::Desktop(_)))
        else {
            panic!("no desktop: {out:?}");
        };
        assert_eq!(d.summary, "a");
        assert!(!d.body.contains('\u{202e}'));
        assert_eq!(d.body.lines().count(), 1, "the origin cannot add lines");
        assert!(d.body.len() <= crate::notify::MAX_BODY_BYTES);
    }

    #[test]
    fn a_toast_plays_the_notification_sound_only_when_in_window_sound_is_on() {
        let sound_of = |settings: NotificationSettings| {
            let mut n = Notifier::new();
            let out = n.on_notification(
                pane(1),
                &ctx_in(win(1), background(), settings),
                "done",
                "",
                Instant::now(),
            );
            match out.iter().find(|d| matches!(d, Delivery::Toast(_))) {
                Some(Delivery::Toast(t)) => t.sound.clone(),
                _ => panic!("no toast: {out:?}"),
            }
        };
        let chime = SoundChoice::Theme("complete".into());
        let on = NotificationSettings {
            sound: chime.clone(),
            ..Default::default()
        };
        assert_eq!(sound_of(on.clone()), Some(chime));
        assert_eq!(
            sound_of(NotificationSettings {
                in_window_sound: false,
                ..on.clone()
            }),
            None
        );
        assert_eq!(
            sound_of(NotificationSettings {
                sound: SoundChoice::None,
                ..on
            }),
            None,
            "no sound chosen, nothing to play"
        );
    }
}
