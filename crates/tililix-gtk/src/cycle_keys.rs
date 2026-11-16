//! Decisions of the recent-use cycle observer, kept free of GTK state so a
//! unit test can run them without a display.
//!
//! A cycle starts when `win.cycle-tabs` runs while some of Ctrl, Alt or Super
//! are held; it lasts until the user lets one of them go (commit) or presses
//! Escape or another key (cancel). Shift is ignored: it never ends a cycle
//! and never starts one.

use gdk4::{Key, ModifierType};
use tililix_core::KeyModifiers;

/// The action whose repeated presses walk a cycle.
pub(crate) const CYCLE_ACTION: &str = "win.cycle-tabs";

/// The action whose press steps a running cycle back instead of running.
const STEP_BACK_ACTION: &str = "win.prev-tab";

/// The Ctrl, Alt and Super modifiers set in `state`; Shift and the lock
/// modifiers are dropped.
pub(crate) fn held_cycle_mods(state: ModifierType) -> KeyModifiers {
    [
        (ModifierType::CONTROL_MASK, KeyModifiers::CTRL),
        (ModifierType::ALT_MASK, KeyModifiers::ALT),
        (ModifierType::SUPER_MASK, KeyModifiers::SUPER),
    ]
    .into_iter()
    .filter(|(mask, _)| state.contains(*mask))
    .fold(KeyModifiers::NONE, |all, (_, m)| all | m)
}

/// The modifier `keyval` is the key of (either side), if it is one that can
/// hold a cycle.
fn cycle_modifier_of(keyval: Key) -> Option<KeyModifiers> {
    match keyval {
        Key::Control_L | Key::Control_R => Some(KeyModifiers::CTRL),
        Key::Alt_L | Key::Alt_R | Key::Meta_L | Key::Meta_R => Some(KeyModifiers::ALT),
        Key::Super_L | Key::Super_R => Some(KeyModifiers::SUPER),
        _ => None,
    }
}

/// Whether releasing `keyval` lets go of one of the modifiers the running
/// cycle was started with, which commits it.
pub(crate) fn releases_cycle_modifier(keyval: Key, cycle_mods: KeyModifiers) -> bool {
    cycle_modifier_of(keyval).is_some_and(|m| cycle_mods.contains(m))
}

/// Whether `keyval` is a key that only changes modifier state.
fn is_modifier_keyval(keyval: Key) -> bool {
    cycle_modifier_of(keyval).is_some()
        || matches!(
            keyval,
            Key::Shift_L
                | Key::Shift_R
                | Key::Hyper_L
                | Key::Hyper_R
                | Key::Caps_Lock
                | Key::Num_Lock
                | Key::ISO_Level3_Shift
        )
}

/// Whether `action` is one of the window actions that switch tabs, which the
/// window itself runs when the focus is outside a terminal and the find card
/// (they dispatch these keys on their own).
pub(crate) fn is_tab_switch_action(action: &str) -> bool {
    matches!(
        action,
        CYCLE_ACTION | "win.next-tab" | "win.prev-tab" | "win.first-tab" | "win.last-tab"
    ) || action
        .strip_prefix("win.switch-tab-")
        .is_some_and(|n| matches!(n, "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9"))
}

/// What a key press does to a running cycle.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PressEffect {
    /// A modifier press: the cycle goes on, the event is left alone.
    Keep,
    /// The cycle's own key: the bound action steps it forward.
    Step,
    /// Down or Right: the observer steps forward and takes the event.
    StepForward,
    /// `win.prev-tab`, Up or Left: the observer steps back and takes the
    /// event.
    StepBack,
    /// Return: the cycle is committed now and the event is taken.
    Commit,
    /// Home: the candidate goes to the first row.
    First,
    /// End: the candidate goes to the last row.
    Last,
    /// Escape: the cycle is cancelled and the terminal never sees the key.
    Cancel,
    /// Any other key: the cycle is cancelled, then the key does its normal
    /// job.
    Abandon,
}

/// The effect of pressing `keyval` on a running cycle. `bound_action` is what
/// the live keybind table binds the press to; a layout-specific character
/// binding is not resolved here, which only matters for a cycle bound to a
/// character key. The switcher's navigation keys (arrows, Return, Home, End)
/// mean the same whatever modifiers are held and win over any binding;
/// otherwise a binding wins over Escape's meaning.
pub(crate) fn press_effect(keyval: Key, bound_action: Option<&str>) -> PressEffect {
    match keyval {
        Key::Down | Key::KP_Down | Key::Right | Key::KP_Right => return PressEffect::StepForward,
        Key::Up | Key::KP_Up | Key::Left | Key::KP_Left => return PressEffect::StepBack,
        Key::Return | Key::KP_Enter | Key::ISO_Enter => return PressEffect::Commit,
        Key::Home | Key::KP_Home => return PressEffect::First,
        Key::End | Key::KP_End => return PressEffect::Last,
        _ => {}
    }
    match bound_action {
        Some(CYCLE_ACTION) => PressEffect::Step,
        Some(STEP_BACK_ACTION) => PressEffect::StepBack,
        _ if is_modifier_keyval(keyval) => PressEffect::Keep,
        _ if keyval == Key::Escape => PressEffect::Cancel,
        _ => PressEffect::Abandon,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gdk4::{Key, ModifierType};
    use tililix_core::KeyModifiers;

    #[test]
    fn held_modifiers_keep_ctrl_alt_super_only() {
        let state = ModifierType::CONTROL_MASK
            | ModifierType::SHIFT_MASK
            | ModifierType::LOCK_MASK
            | ModifierType::ALT_MASK
            | ModifierType::SUPER_MASK;
        assert_eq!(
            held_cycle_mods(state),
            KeyModifiers::CTRL | KeyModifiers::ALT | KeyModifiers::SUPER
        );
        assert_eq!(
            held_cycle_mods(ModifierType::SHIFT_MASK | ModifierType::LOCK_MASK),
            KeyModifiers::NONE
        );
        assert_eq!(held_cycle_mods(ModifierType::empty()), KeyModifiers::NONE);
    }

    #[test]
    fn only_a_cycle_modifier_release_ends_the_cycle() {
        let ctrl = KeyModifiers::CTRL;
        assert!(releases_cycle_modifier(Key::Control_L, ctrl));
        assert!(releases_cycle_modifier(Key::Control_R, ctrl));
        assert!(!releases_cycle_modifier(Key::Alt_L, ctrl));
        assert!(!releases_cycle_modifier(Key::Shift_L, ctrl));
        assert!(!releases_cycle_modifier(Key::Tab, ctrl));
        assert!(releases_cycle_modifier(Key::Super_R, KeyModifiers::SUPER));
        assert!(releases_cycle_modifier(
            Key::Alt_R,
            KeyModifiers::CTRL | KeyModifiers::ALT
        ));
        assert!(!releases_cycle_modifier(Key::Control_L, KeyModifiers::NONE));
    }

    #[test]
    fn only_tab_switching_actions_are_run_by_the_window() {
        for yes in [
            "win.cycle-tabs",
            "win.next-tab",
            "win.prev-tab",
            "win.first-tab",
            "win.last-tab",
            "win.switch-tab-1",
            "win.switch-tab-9",
        ] {
            assert!(is_tab_switch_action(yes), "{yes}");
        }
        for no in [
            "win.new-tab",
            "win.close-tab",
            "win.switch-tab-0",
            "win.switch-tab-10",
            "win.switch-tab-",
            "terminal.copy",
            "",
        ] {
            assert!(!is_tab_switch_action(no), "{no}");
        }
    }

    #[test]
    fn navigation_keys_win_over_bindings() {
        let effect = press_effect;
        for key in [Key::Down, Key::KP_Down, Key::Right, Key::KP_Right] {
            assert_eq!(effect(key, None), PressEffect::StepForward);
            assert_eq!(effect(key, Some("terminal.copy")), PressEffect::StepForward);
        }
        for key in [Key::Up, Key::KP_Up, Key::Left, Key::KP_Left] {
            assert_eq!(effect(key, Some("win.next-tab")), PressEffect::StepBack);
        }
        for key in [Key::Return, Key::KP_Enter] {
            assert_eq!(effect(key, None), PressEffect::Commit);
            assert_eq!(effect(key, Some("win.new-tab")), PressEffect::Commit);
        }
        assert_eq!(effect(Key::Home, Some("win.first-tab")), PressEffect::First);
        assert_eq!(effect(Key::End, Some("win.last-tab")), PressEffect::Last);
    }

    #[test]
    fn press_effects_follow_the_spec_table() {
        let effect = press_effect;
        assert_eq!(effect(Key::Tab, Some("win.cycle-tabs")), PressEffect::Step);
        assert_eq!(
            effect(Key::Tab, Some("win.prev-tab")),
            PressEffect::StepBack
        );
        assert_eq!(
            effect(Key::Page_Up, Some("win.prev-tab")),
            PressEffect::StepBack
        );
        assert_eq!(effect(Key::Escape, None), PressEffect::Cancel);
        assert_eq!(effect(Key::Control_L, None), PressEffect::Keep);
        assert_eq!(effect(Key::Shift_R, None), PressEffect::Keep);
        assert_eq!(effect(Key::Caps_Lock, None), PressEffect::Keep);
        assert_eq!(effect(Key::ISO_Level3_Shift, None), PressEffect::Keep);
        assert_eq!(effect(Key::a, None), PressEffect::Abandon);
        assert_eq!(effect(Key::Tab, None), PressEffect::Abandon);
        assert_eq!(
            effect(Key::Page_Down, Some("win.next-tab")),
            PressEffect::Abandon
        );
        assert_eq!(
            effect(Key::Escape, Some("win.cycle-tabs")),
            PressEffect::Step
        );
    }
}
