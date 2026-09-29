/// Action the GTK layer should take after a key repeat state transition.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RepeatAction {
    /// Arm a new fallback repeat timer with these bytes.
    Arm {
        /// Encoded key bytes to send on each repeat tick.
        bytes: Vec<u8>,
    },
    /// Cancel any running fallback repeat timer.
    CancelTimer,
    /// No timer change needed.
    NoOp,
}

/// Pure state machine tracking the fallback key repeat lifecycle.
///
/// GTK4's Wayland backend has a bug where releasing key A cancels the
/// repeat timer for key B. This struct tracks which key is active so
/// the GTK layer can arm/cancel a fallback timer correctly.
///
/// No GLib dependency — the caller maps `RepeatAction` to actual timer ops.
pub struct KeyRepeatState {
    active_keycode: Option<u32>,
}

impl KeyRepeatState {
    /// Create a new state machine with no active repeat.
    pub fn new() -> Self {
        Self {
            active_keycode: None,
        }
    }

    /// Arm the fallback repeat for a newly pressed key.
    ///
    /// Clears any prior repeat state before arming. Returns `Arm` with
    /// the bytes the GTK layer should clone into its timer closure.
    pub fn arm(&mut self, keycode: u32, bytes: Vec<u8>) -> RepeatAction {
        self.clear();
        self.active_keycode = Some(keycode);
        RepeatAction::Arm { bytes }
    }

    /// Handle a GTK repeat event for the given keycode.
    ///
    /// If the keycode matches the active repeat, returns `CancelTimer`
    /// (GTK is handling repeat — cancel our fallback) but keeps the
    /// keycode so subsequent GTK repeats are still recognized.
    pub fn on_gtk_repeat(&self, keycode: u32) -> RepeatAction {
        if self.active_keycode == Some(keycode) {
            RepeatAction::CancelTimer
        } else {
            RepeatAction::NoOp
        }
    }

    /// Handle a key release for the given keycode.
    ///
    /// If the keycode matches the active repeat, clears all state and
    /// returns `CancelTimer`. A release for a different key returns
    /// `NoOp` — the active repeat continues.
    pub fn on_release(&mut self, keycode: u32) -> RepeatAction {
        if self.active_keycode == Some(keycode) {
            self.clear();
            RepeatAction::CancelTimer
        } else {
            RepeatAction::NoOp
        }
    }

    /// Drop the active repeat because the widget lost keyboard focus.
    ///
    /// The held key's release goes to whichever widget has the focus now,
    /// so `on_release` would never run here and the fallback timer would
    /// repeat forever. Returns `CancelTimer` when a key was active.
    pub fn on_focus_lost(&mut self) -> RepeatAction {
        if self.active_keycode.is_some() {
            self.clear();
            RepeatAction::CancelTimer
        } else {
            RepeatAction::NoOp
        }
    }

    /// Return the currently active keycode, if any.
    pub fn active_keycode(&self) -> Option<u32> {
        self.active_keycode
    }

    /// Clear all repeat state.
    fn clear(&mut self) {
        self.active_keycode = None;
    }
}

impl Default for KeyRepeatState {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY_A: u32 = 38;
    const KEY_B: u32 = 56;

    #[test]
    fn fresh_arm_returns_arm() {
        let mut state = KeyRepeatState::new();
        let action = state.arm(KEY_A, vec![b'a']);
        assert_eq!(action, RepeatAction::Arm { bytes: vec![b'a'] });
        assert_eq!(state.active_keycode(), Some(KEY_A));
    }

    #[test]
    fn armed_release_same_key_cancels() {
        let mut state = KeyRepeatState::new();
        state.arm(KEY_A, vec![b'a']);
        let action = state.on_release(KEY_A);
        assert_eq!(action, RepeatAction::CancelTimer);
        assert_eq!(state.active_keycode(), None);
    }

    #[test]
    fn armed_release_different_key_is_noop() {
        let mut state = KeyRepeatState::new();
        state.arm(KEY_A, vec![b'a']);
        let action = state.on_release(KEY_B);
        assert_eq!(action, RepeatAction::NoOp);
        assert_eq!(state.active_keycode(), Some(KEY_A));
    }

    #[test]
    fn armed_gtk_repeat_same_key_cancels_timer_keeps_keycode() {
        let mut state = KeyRepeatState::new();
        state.arm(KEY_A, vec![b'a']);
        let action = state.on_gtk_repeat(KEY_A);
        assert_eq!(action, RepeatAction::CancelTimer);
        assert_eq!(state.active_keycode(), Some(KEY_A));
    }

    #[test]
    fn consecutive_gtk_repeats_both_recognized() {
        let mut state = KeyRepeatState::new();
        state.arm(KEY_A, vec![b'a']);
        let first = state.on_gtk_repeat(KEY_A);
        let second = state.on_gtk_repeat(KEY_A);
        assert_eq!(first, RepeatAction::CancelTimer);
        assert_eq!(second, RepeatAction::CancelTimer);
        assert_eq!(state.active_keycode(), Some(KEY_A));
    }

    #[test]
    fn arm_new_key_cancels_previous() {
        let mut state = KeyRepeatState::new();
        state.arm(KEY_A, vec![b'a']);
        let action = state.arm(KEY_B, vec![b'b']);
        assert_eq!(action, RepeatAction::Arm { bytes: vec![b'b'] });
        assert_eq!(state.active_keycode(), Some(KEY_B));
    }

    #[test]
    fn armed_gtk_repeat_different_key_is_noop() {
        let mut state = KeyRepeatState::new();
        state.arm(KEY_A, vec![b'a']);
        let action = state.on_gtk_repeat(KEY_B);
        assert_eq!(action, RepeatAction::NoOp);
        assert_eq!(state.active_keycode(), Some(KEY_A));
    }

    #[test]
    fn fresh_release_is_noop() {
        let mut state = KeyRepeatState::new();
        let action = state.on_release(KEY_A);
        assert_eq!(action, RepeatAction::NoOp);
        assert_eq!(state.active_keycode(), None);
    }

    #[test]
    fn focus_lost_while_armed_cancels_and_forgets_the_key() {
        let mut state = KeyRepeatState::new();
        state.arm(KEY_A, vec![b'\r']);
        assert_eq!(state.on_focus_lost(), RepeatAction::CancelTimer);
        assert_eq!(state.active_keycode(), None);
        // The late release (delivered here after focus returns) is harmless.
        assert_eq!(state.on_release(KEY_A), RepeatAction::NoOp);
    }

    #[test]
    fn focus_lost_without_a_key_is_noop() {
        let mut state = KeyRepeatState::new();
        assert_eq!(state.on_focus_lost(), RepeatAction::NoOp);
    }

    #[test]
    fn fresh_gtk_repeat_is_noop() {
        let state = KeyRepeatState::new();
        let action = state.on_gtk_repeat(KEY_A);
        assert_eq!(action, RepeatAction::NoOp);
        assert_eq!(state.active_keycode(), None);
    }
}
