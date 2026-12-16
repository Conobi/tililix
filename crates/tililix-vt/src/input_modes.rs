//! The terminal state a host's key, mouse and wheel encoders read, copied out in one call.
//!
//! libghostty-vt has no getter for its encoder options, so a host that encodes elsewhere
//! (the engine's encoders, until the engine owns the terminal) reads what can be read here
//! and probes the rest on libghostty's own encoders.

use crate::ffi;
use crate::terminal::Terminal;

/// Mode bits and screen facts that decide how keys, the mouse and the wheel are encoded.
///
/// Mouse tracking and format are not here beyond "tracking is on": libghostty keeps one value
/// for each (last enabled wins, any disable clears), which the mode bits cannot reconstruct.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct InputModes {
    /// DECCKM (mode 1): cursor keys send SS3.
    pub cursor_keys: bool,
    /// DECKPAM (mode 66): application keypad.
    pub keypad_keys: bool,
    /// DECBKM (mode 67): Backspace sends BS.
    pub backarrow_key: bool,
    /// Mode 1035: the keypad stays numeric.
    pub ignore_keypad_with_numlock: bool,
    /// Mode 1036: Alt sends an ESC prefix.
    pub alt_esc_prefix: bool,
    /// The active screen's Kitty keyboard flags, low five bits.
    pub kitty_flags: u8,
    /// The alternate screen is showing.
    pub alternate_screen: bool,
    /// Any mouse tracking mode (9, 1000, 1002, 1003) is on.
    pub mouse_tracking: bool,
    /// Mode 1007: the wheel becomes cursor keys on the alternate screen.
    pub alternate_scroll: bool,
}

impl Terminal {
    /// The mode snapshot; reads a live terminal only, no allocation.
    pub fn input_modes(&self) -> InputModes {
        let handle = self.raw_handle();
        let mode = |mode| ffi::terminal_mode(handle, mode).unwrap_or(false);
        InputModes {
            cursor_keys: mode(ffi::GHOSTTY_MODE_CURSOR_KEYS),
            keypad_keys: mode(ffi::GHOSTTY_MODE_KEYPAD_KEYS),
            backarrow_key: mode(ffi::GHOSTTY_MODE_BACKARROW_KEY_MODE),
            ignore_keypad_with_numlock: mode(ffi::GHOSTTY_MODE_IGNORE_KEYPAD_WITH_NUMLOCK),
            alt_esc_prefix: mode(ffi::GHOSTTY_MODE_ALT_ESC_PREFIX),
            kitty_flags: ffi::terminal_kitty_keyboard_flags(handle) & 0x1F,
            alternate_screen: ffi::terminal_alternate_screen(handle),
            mouse_tracking: ffi::terminal_mouse_tracking(handle),
            alternate_scroll: mode(ffi::GHOSTTY_MODE_ALTERNATE_SCROLL),
        }
    }
}
