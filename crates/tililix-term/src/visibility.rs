//! Pane visibility and focus as plain data, and what a change between two
//! samples asks the widget to do. GTK-free, so the states Xvfb cannot
//! produce (a suspended or minimized toplevel) are covered here.
//!
//! Hidden is not unfocused: an unfocused pane in a shown window still draws.

/// Where a pane is shown, as the GTK side last sampled it (on map/unmap,
/// toplevel suspend/activity changes and focus changes).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PaneVisibility {
    pub mapped: bool,
    pub toplevel_suspended: bool,
    pub toplevel_minimized: bool,
    pub has_focus: bool,
    pub window_active: bool,
}

impl PaneVisibility {
    /// On screen: mapped (the selected tab, not behind a maximized sibling;
    /// tab-overview thumbnails are mapped) in a toplevel that is neither
    /// suspended nor minimized.
    pub fn visible(&self) -> bool {
        self.mapped && !self.toplevel_suspended && !self.toplevel_minimized
    }

    /// Receives the keystrokes: keyboard focus inside the active window.
    pub fn focused(&self) -> bool {
        self.has_focus && self.window_active
    }

    /// The only state in which a cursor blink timer may exist.
    pub fn blinks(&self) -> bool {
        self.visible() && self.focused()
    }
}

/// What the blink timer must do after a sample.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BlinkChange {
    None,
    Start,
    Stop,
}

/// What the widget must do after a sample: `revealed` → full copy and
/// draw; `hidden` → free the snapshot. Both false when visibility held.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VisibilityChange {
    pub revealed: bool,
    pub hidden: bool,
    pub blink: BlinkChange,
}

/// The edges between two samples of the same pane.
pub fn transition(prev: PaneVisibility, next: PaneVisibility) -> VisibilityChange {
    let blink = match (prev.blinks(), next.blinks()) {
        (false, true) => BlinkChange::Start,
        (true, false) => BlinkChange::Stop,
        _ => BlinkChange::None,
    };
    VisibilityChange {
        revealed: !prev.visible() && next.visible(),
        hidden: prev.visible() && !next.visible(),
        blink,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every combination of the five inputs.
    fn every_state() -> impl Iterator<Item = PaneVisibility> {
        (0u8..32).map(|b| PaneVisibility {
            mapped: b & 1 != 0,
            toplevel_suspended: b & 2 != 0,
            toplevel_minimized: b & 4 != 0,
            has_focus: b & 8 != 0,
            window_active: b & 16 != 0,
        })
    }

    #[test]
    fn visible_means_mapped_in_a_shown_toplevel() {
        for v in every_state() {
            let expected = v.mapped && !v.toplevel_suspended && !v.toplevel_minimized;
            assert_eq!(v.visible(), expected, "{v:?}");
        }
    }

    #[test]
    fn focused_means_keyboard_focus_in_an_active_window() {
        for v in every_state() {
            assert_eq!(v.focused(), v.has_focus && v.window_active, "{v:?}");
        }
    }

    #[test]
    fn only_a_visible_focused_pane_blinks() {
        for v in every_state() {
            assert_eq!(v.blinks(), v.visible() && v.focused(), "{v:?}");
        }
    }

    #[test]
    fn an_unfocused_pane_in_a_shown_window_is_visible() {
        let v = PaneVisibility {
            mapped: true,
            ..Default::default()
        };
        assert!(v.visible());
        assert!(!v.focused());
        assert!(!v.blinks());
    }

    /// Wayland reports only `suspended` (other workspace, minimized, fully
    /// covered); Xvfb can produce neither state.
    #[test]
    fn a_suspended_or_minimized_toplevel_hides_a_focused_mapped_pane() {
        let shown = PaneVisibility {
            mapped: true,
            has_focus: true,
            window_active: true,
            ..Default::default()
        };
        assert!(shown.blinks());
        for hidden in [
            PaneVisibility {
                toplevel_suspended: true,
                ..shown
            },
            PaneVisibility {
                toplevel_minimized: true,
                ..shown
            },
        ] {
            assert!(!hidden.visible(), "{hidden:?}");
            assert!(
                hidden.focused(),
                "hiding does not take the focus away: {hidden:?}"
            );
            assert!(!hidden.blinks(), "{hidden:?}");
        }
    }

    #[test]
    fn a_new_pane_is_hidden_and_does_not_blink() {
        let v = PaneVisibility::default();
        assert!(!v.visible());
        assert!(!v.blinks());
    }

    #[test]
    fn every_transition_follows_the_edges_of_visible_and_blinks() {
        for prev in every_state() {
            for next in every_state() {
                let change = transition(prev, next);
                assert_eq!(
                    change.revealed,
                    !prev.visible() && next.visible(),
                    "{prev:?} → {next:?}"
                );
                assert_eq!(
                    change.hidden,
                    prev.visible() && !next.visible(),
                    "{prev:?} → {next:?}"
                );
                let blink = match (prev.blinks(), next.blinks()) {
                    (false, true) => BlinkChange::Start,
                    (true, false) => BlinkChange::Stop,
                    _ => BlinkChange::None,
                };
                assert_eq!(change.blink, blink, "{prev:?} → {next:?}");
            }
        }
    }

    #[test]
    fn deactivating_the_window_stops_the_blink_but_keeps_the_pane_drawn() {
        let active = PaneVisibility {
            mapped: true,
            has_focus: true,
            window_active: true,
            ..Default::default()
        };
        let inactive = PaneVisibility {
            window_active: false,
            ..active
        };
        assert_eq!(
            transition(active, inactive),
            VisibilityChange {
                revealed: false,
                hidden: false,
                blink: BlinkChange::Stop
            }
        );
    }

    #[test]
    fn un_suspending_a_focused_pane_reveals_it_and_restarts_the_blink() {
        let shown = PaneVisibility {
            mapped: true,
            has_focus: true,
            window_active: true,
            ..Default::default()
        };
        let suspended = PaneVisibility {
            toplevel_suspended: true,
            ..shown
        };
        assert_eq!(
            transition(shown, suspended),
            VisibilityChange {
                revealed: false,
                hidden: true,
                blink: BlinkChange::Stop
            }
        );
        assert_eq!(
            transition(suspended, shown),
            VisibilityChange {
                revealed: true,
                hidden: false,
                blink: BlinkChange::Start
            }
        );
    }

    #[test]
    fn an_identical_sample_changes_nothing() {
        for v in every_state() {
            assert_eq!(
                transition(v, v),
                VisibilityChange {
                    revealed: false,
                    hidden: false,
                    blink: BlinkChange::None
                }
            );
        }
    }
}
