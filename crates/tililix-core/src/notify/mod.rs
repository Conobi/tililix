//! Attention routing for pane events: OSC 9/777 notifications, the bell and
//! OSC 9;4 progress.
//!
//! Pure: no GTK, no I/O, no clock. `tililix-gtk` reads each pane's
//! [`VisibilityInputs`] from the live widgets, passes `Instant`s in, and
//! turns the deliveries it gets back into widgets and desktop notifications.
//! State is keyed by [`PaneId`], so it follows a pane across tabs and
//! windows; a tab's state is derived from its panes on demand.
//!
//! Notification text is untrusted (any program, or `cat` of a crafted file,
//! can emit it): it is sanitised before it is stored and must only ever be
//! shown as plain text.

use crate::PaneId;

mod event_sound;
mod policy;
mod rate;
mod routing;
mod sanitize;
pub mod sound;
mod sound_choice;
mod sound_format;
pub mod sound_theme;
mod state;

pub use sound::{route_sound, ServerSound, SoundHint, SoundRoute, MAX_SOUND_FILE_BYTES};
pub use sound_choice::{
    is_file_path, is_theme_id, SoundChoice, SoundChoiceError, SoundUse, MAX_THEME_ID_LEN,
};
pub use sound_format::{classify, sniff, Sniffed, SoundFormat, SNIFF_BYTES};

pub use crate::pane_indicators::{header_exists, ProgressBadge, ProgressGlyph};
pub use event_sound::{
    cache_control, context_props, file_event_id, play_props, CacheControl, EventSound, FileStamp,
    PlayKind, PlaySource, XDG_THEME_NAME,
};
pub use policy::{escalate, EventKind, Surfaces};
pub use rate::{DEDUPE_WINDOW, MIN_DELIVERY_INTERVAL};
pub use routing::{
    attention_rgb, AccentColor, Column, GlobalNotificationSettings, RouteInputs, Routing,
    ToastPosition,
};
pub use sanitize::{
    desktop_body, desktop_summary, origin_label, sanitize, toast_label, truncate_graphemes,
    Sanitized, MAX_BODY_BYTES, MAX_BODY_GRAPHEMES, MAX_BODY_LINES, MAX_CLUSTER_CHARS,
    MAX_LABEL_BYTES, MAX_LABEL_GRAPHEMES, MAX_SUMMARY_BYTES, MAX_SUMMARY_GRAPHEMES,
    MAX_TITLE_BYTES, MAX_TITLE_GRAPHEMES, MAX_TOAST_LABEL_BYTES, MAX_TOAST_LABEL_GRAPHEMES,
};
pub use state::{
    AttentionKind, BellAlert, Delivery, DesktopNotification, Notifier, PaneContext, PaneStatus,
    TabStatus, Toast, ToastHost, BELL_INTERVAL, PROGRESS_TIMEOUT,
};
pub use tililix_engine::effects::ProgressState;

/// `[profiles.<name>.notifications.bell]`. A bell never toasts or posts a
/// desktop notification, whatever these say.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BellSettings {
    pub sound: SoundChoice,
    /// A ripple of the pane's colour over its header (the window bar for a
    /// lone pane), with a bell icon among its indicators.
    pub flash: bool,
    /// The header tint and icon (or the corner indicator), the tab icon and
    /// needs-attention. Off, a bell marks nothing.
    pub indicator: bool,
}

impl Default for BellSettings {
    /// The desktop bell, flash and indicator on.
    fn default() -> Self {
        Self {
            sound: SoundUse::Bell.default_choice(),
            flash: true,
            indicator: true,
        }
    }
}

/// Per-profile switches, `[profiles.<name>.notifications]`. Read from the
/// pane's current profile at event time.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NotificationSettings {
    pub bell: BellSettings,
    /// OSC 9/777 notifications on every surface, not only desktop pop-ups.
    pub desktop: bool,
    /// OSC 9;4 progress indicators.
    pub progress: bool,
    /// The notification's sound (never `DesktopBell`: the parser refuses it).
    pub sound: SoundChoice,
    /// Whether an in-window toast plays `sound` too.
    pub in_window_sound: bool,
}

impl Default for NotificationSettings {
    /// Everything on, desktop bell, message sound.
    fn default() -> Self {
        Self {
            bell: BellSettings::default(),
            desktop: true,
            progress: true,
            sound: SoundUse::Notification.default_choice(),
            in_window_sound: true,
        }
    }
}

/// Where a pane stands relative to the user's eyes, most hidden first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Visibility {
    WindowInactive,
    BackgroundTab,
    Focused,
    VisibleUnfocused,
}

/// The facts the GTK layer reads to place a pane; [`Self::visibility`]
/// applies the precedence.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct VisibilityInputs {
    /// The pane's window is the active toplevel. An in-window dialog or
    /// popover keeps it active.
    pub window_active: bool,
    /// The pane's tab is its window's selected tab.
    pub tab_selected: bool,
    /// Another pane of the tab is maximised, hiding this one.
    pub hidden_by_maximized: bool,
    /// The window's tab overview is open.
    pub overview_open: bool,
    /// The pane is its tab's focused pane. This is the model's focus, so a
    /// dialog or popover over it does not unfocus it.
    pub pane_focused: bool,
}

impl VisibilityInputs {
    /// First match wins: inactive window, then hidden (background tab,
    /// maximised sibling, overview), then focused, else visible but unfocused.
    pub fn visibility(&self) -> Visibility {
        if !self.window_active {
            Visibility::WindowInactive
        } else if !self.tab_selected || self.hidden_by_maximized || self.overview_open {
            Visibility::BackgroundTab
        } else if self.pane_focused {
            Visibility::Focused
        } else {
            Visibility::VisibleUnfocused
        }
    }
}

/// The value used by the most entries of `values` (one per pane, in tab
/// order): the scheme a toast for a mixed-profile tab wears. A tie goes to
/// `focused` (the focused pane's value) when it is among the tied, else to
/// the tied value seen first.
pub fn most_used<T: PartialEq>(values: impl IntoIterator<Item = T>, focused: T) -> Option<T> {
    let mut counts: Vec<(T, usize)> = Vec::new();
    for value in values {
        match counts.iter_mut().find(|(v, _)| *v == value) {
            Some((_, n)) => *n += 1,
            None => counts.push((value, 1)),
        }
    }
    let top = counts.iter().map(|(_, n)| *n).max()?;
    let mut tied = counts.into_iter().filter(|(_, n)| *n == top);
    let first = tied.next()?.0;
    if first == focused {
        return Some(first);
    }
    Some(tied.find(|(v, _)| *v == focused).map_or(first, |(v, _)| v))
}

/// The `app.focus-pane` parameter for `pane`: `"<nonce>:<hyphenated uuid>"`.
pub fn focus_target(nonce: &str, pane: PaneId) -> String {
    format!("{nonce}:{pane}")
}

/// Parses an `app.focus-pane` parameter.
///
/// The input is untrusted: any local process can activate the action over
/// `org.gtk.Actions`. It is accepted only when the nonce matches exactly (an
/// empty nonce never matches) and the rest is a hyphenated, non-nil uuid.
pub fn parse_focus_target(target: &str, nonce: &str) -> Option<PaneId> {
    let (given, pane) = target.split_once(':')?;
    if nonce.is_empty() || given != nonce || pane.len() != 36 {
        return None;
    }
    let pane: PaneId = pane.parse().ok()?;
    (!pane.is_nil()).then_some(pane)
}

#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;

    fn inputs(bits: u8) -> VisibilityInputs {
        VisibilityInputs {
            window_active: bits & 1 != 0,
            tab_selected: bits & 2 != 0,
            hidden_by_maximized: bits & 4 != 0,
            overview_open: bits & 8 != 0,
            pane_focused: bits & 16 != 0,
        }
    }

    #[test]
    fn an_inactive_window_outranks_everything() {
        for bits in (0u8..32).filter(|b| b & 1 == 0) {
            assert_eq!(
                inputs(bits).visibility(),
                Visibility::WindowInactive,
                "{bits:05b}"
            );
        }
    }

    #[test]
    fn a_hidden_pane_in_an_active_window_is_a_background_tab_even_when_focused() {
        for bits in (0u8..32).filter(|b| b & 1 != 0) {
            let i = inputs(bits);
            if !i.tab_selected || i.hidden_by_maximized || i.overview_open {
                assert_eq!(i.visibility(), Visibility::BackgroundTab, "{bits:05b}");
            }
        }
    }

    #[test]
    fn a_shown_pane_is_focused_or_visible_unfocused() {
        let shown = |focused| VisibilityInputs {
            window_active: true,
            tab_selected: true,
            pane_focused: focused,
            ..Default::default()
        };
        assert_eq!(shown(true).visibility(), Visibility::Focused);
        assert_eq!(shown(false).visibility(), Visibility::VisibleUnfocused);
    }

    #[test]
    fn default_settings_enable_everything() {
        let d = NotificationSettings::default();
        assert_eq!(
            (d.desktop, d.progress, d.in_window_sound),
            (true, true, true)
        );
        assert_eq!(
            d.bell,
            BellSettings {
                sound: SoundChoice::DesktopBell,
                flash: true,
                indicator: true
            }
        );
        assert_eq!(d.sound, SoundChoice::Theme("message-new-instant".into()));
    }

    #[test]
    fn the_most_used_scheme_wins_and_a_tie_goes_to_the_focused_panes() {
        assert_eq!(most_used(["a", "b", "b"], "a"), Some("b"));
        assert_eq!(
            most_used(["a", "b"], "b"),
            Some("b"),
            "a tie: the focused one"
        );
        assert_eq!(most_used(["a", "b", "c", "c", "a"], "c"), Some("c"));
        assert_eq!(
            most_used(["a", "b", "c", "c", "a"], "b"),
            Some("a"),
            "the focused pane is not among the tied: the first of them"
        );
        assert_eq!(most_used(["a"], "zz"), Some("a"));
        assert_eq!(most_used(Vec::<&str>::new(), "a"), None);
    }

    #[test]
    fn focus_target_round_trips() {
        let pane = PaneId(Uuid::from_u128(7));
        let target = focus_target("n0nce", pane);
        assert_eq!(target, format!("n0nce:{pane}"));
        assert_eq!(parse_focus_target(&target, "n0nce"), Some(pane));
    }

    #[test]
    fn focus_target_rejects_hostile_input() {
        let p = PaneId(Uuid::from_u128(7));
        let pane = p.to_string();
        let bad = [
            format!("other:{pane}"),
            format!("n0nc:{pane}"),
            format!("n0ncee:{pane}"),
            format!(":{pane}"),
            pane.clone(),
            format!("n0nce:{}", p.0.simple()),
            format!("n0nce:{{{pane}}}"),
            format!("n0nce:urn:uuid:{pane}"),
            format!("n0nce:{pane}:x"),
            format!("n0nce:{pane} "),
            format!("n0nce:{}", Uuid::nil()),
            "n0nce:".to_string(),
            String::new(),
            format!("n0nce:{}", "a".repeat(1 << 16)),
        ];
        for target in bad {
            assert_eq!(parse_focus_target(&target, "n0nce"), None, "{target:?}");
        }
        assert_eq!(
            parse_focus_target(&format!(":{pane}"), ""),
            None,
            "an empty nonce never matches"
        );
    }
}
