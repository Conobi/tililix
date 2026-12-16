//! Hand-over only (feature `input-shadow`): the libghostty path runs beside the engine's on the
//! same events, and every difference the reviewed list does not explain is logged. Deleted with
//! `reference.rs`.

use gtk4::gdk;
use tililix_vt::{MouseAction, Terminal};

use super::reference::ReferenceInput;
use super::reviewed::{delivered_new, delivered_old, judge, KeyInputs, Verdict};
use super::{KeyOutcome, ScrollAction};

/// The old encoder and its own held-button state, fed the same events.
pub(super) struct Shadow {
    reference: ReferenceInput,
}

impl Shadow {
    /// Creates the reference encoder.
    pub(super) fn new() -> Self {
        Self {
            reference: ReferenceInput::new(),
        }
    }

    /// Compares a key press.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn key_press(
        &mut self,
        outcome: &KeyOutcome,
        keyval: gdk::Key,
        keycode: u32,
        state: gdk::ModifierType,
        commit: &str,
        composing: bool,
        terminal: &Terminal,
    ) {
        let old = self
            .reference
            .encode_key_press(keyval, keycode, state, commit, composing, terminal);
        let inputs = KeyInputs::new(keyval, keycode, state, commit, composing, false, terminal);
        let verdict = judge(
            &inputs,
            &delivered_old(old.clone(), commit),
            &delivered_new(outcome, commit),
        );
        if verdict == Verdict::Mismatch {
            log::error!(
                target: "input-shadow",
                "key press differs: keyval {:?} keycode {keycode} state {state:?} commit {commit:?} \
                 composing {composing}: libghostty {old:?}, engine {outcome:?}",
                keyval.name()
            );
        }
    }

    /// Compares a key release.
    pub(super) fn key_release(
        &mut self,
        bytes: &Option<Vec<u8>>,
        keyval: gdk::Key,
        keycode: u32,
        state: gdk::ModifierType,
        composing: bool,
        terminal: &Terminal,
    ) {
        let old = self
            .reference
            .encode_key_release(keyval, keycode, state, composing, terminal);
        if &old != bytes {
            log::error!(
                target: "input-shadow",
                "key release differs: keyval {:?} keycode {keycode} state {state:?}: libghostty {old:?}, engine {bytes:?}",
                keyval.name()
            );
        }
    }

    /// Compares a mouse button event.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn button(
        &mut self,
        bytes: &Option<Vec<u8>>,
        gdk_button: u32,
        action: MouseAction,
        position: (f64, f64),
        modifier: gdk::ModifierType,
        terminal: &Terminal,
        screen_size: (u32, u32),
        cell_size: (u32, u32),
    ) {
        let old = self.reference.encode_mouse_button(
            gdk_button,
            action,
            position,
            modifier,
            terminal,
            screen_size,
            cell_size,
        );
        if &old != bytes {
            log::error!(target: "input-shadow", "mouse {action:?} b{gdk_button} at {position:?} differs: libghostty {old:?}, engine {bytes:?}");
        }
    }

    /// Compares a pointer motion.
    pub(super) fn motion(
        &mut self,
        bytes: &Option<Vec<u8>>,
        position: (f64, f64),
        modifier: gdk::ModifierType,
        terminal: &Terminal,
        screen_size: (u32, u32),
        cell_size: (u32, u32),
    ) {
        let old = self.reference.encode_mouse_motion(
            position,
            modifier,
            terminal,
            screen_size,
            cell_size,
        );
        if &old != bytes {
            log::error!(target: "input-shadow", "motion at {position:?} differs: libghostty {old:?}, engine {bytes:?}");
        }
    }

    /// Compares a wheel step.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn scroll(
        &mut self,
        action: &ScrollAction,
        dy: f64,
        position: (f64, f64),
        modifier: gdk::ModifierType,
        terminal: &Terminal,
        mouse_tracking: bool,
        screen_size: (u32, u32),
        cell_size: (u32, u32),
    ) {
        let old = self.reference.encode_scroll(
            dy,
            position,
            modifier,
            terminal,
            mouse_tracking,
            screen_size,
            cell_size,
        );
        if &old != action {
            log::error!(target: "input-shadow", "wheel {dy} at {position:?} differs: libghostty {old:?}, engine {action:?}");
        }
    }

    /// Mirrors a forgotten button.
    pub(super) fn forget(&mut self, gdk_button: u32) {
        self.reference.forget_button(gdk_button);
    }
}
