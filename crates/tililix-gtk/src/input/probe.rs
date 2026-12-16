//! Where the engine's encoders get their modes from at this stage: libghostty.
//!
//! What libghostty exposes is read (`Terminal::input_modes`). Three facts it keeps behind its
//! own encoders are probed on those encoders with fixed events, so they are right by
//! construction: modifyOtherKeys state 2, the mouse event mode and the mouse format. Deleted
//! when the engine's terminal provides `key_modes`, `mouse_modes` and `alt_scroll_modes`.

use tililix_engine::input::{
    AltScrollModes, KeyModes, KittyFlags, MouseFormat, MouseModes, MouseTracking,
};
use tililix_vt::{
    ffi, InputModes, Key as VtKey, KeyAction as VtKeyAction, KeyEncoder, KeyEvent as VtKeyEvent,
    MouseAction, MouseButton as VtButton, MouseEncoder, Terminal,
};

/// The probe grid: 1000 columns of 8 px, one row of 16 px.
const SCREEN: (u32, u32) = (8000, 16);
/// Cell size of the probe grid.
const CELL: (u32, u32) = (8, 16);
/// Column 200: the X10 report is one byte per coordinate there, the UTF-8 one two, the SGR
/// one prints 201 and SGR-pixels prints the pixel.
const PROBE_X: f32 = 1600.0;

/// libghostty's encoders used as mode detectors; one per input object.
pub(super) struct ModeProbe {
    key: KeyEncoder,
    key_event: VtKeyEvent,
    mouse: MouseEncoder,
}

impl ModeProbe {
    /// Creates the probe encoders.
    pub(super) fn new() -> Self {
        Self {
            key: KeyEncoder::new().expect("ghostty key encoder"),
            key_event: VtKeyEvent::new().expect("ghostty key event"),
            mouse: MouseEncoder::new().expect("ghostty mouse encoder"),
        }
    }

    /// The key modes of `terminal`. With a Kitty flag set the Kitty path decides and
    /// modifyOtherKeys is irrelevant, so it reads as off.
    pub(super) fn key_modes(&mut self, terminal: &Terminal) -> KeyModes {
        let modes = terminal.input_modes();
        let kitty = KittyFlags::from_bits_truncate(modes.kitty_flags);
        KeyModes {
            cursor_keys_application: modes.cursor_keys,
            keypad_application: modes.keypad_keys,
            backarrow_sends_bs: modes.backarrow_key,
            ignore_keypad_with_numlock: modes.ignore_keypad_with_numlock,
            alt_sends_escape_prefix: modes.alt_esc_prefix,
            modify_other_keys_2: kitty.is_empty() && self.modify_other_keys_2(terminal),
            kitty,
        }
    }

    /// The mouse modes of `terminal`; the default (no tracking) when nothing is tracked.
    pub(super) fn mouse_modes(&mut self, terminal: &Terminal) -> MouseModes {
        if !terminal.input_modes().mouse_tracking {
            return MouseModes::default();
        }
        self.mouse.sync_from_terminal(terminal);
        self.mouse.set_size(SCREEN.0, SCREEN.1, CELL.0, CELL.1);
        let tracking = if self
            .report(MouseAction::Press, Some(VtButton::Left), 0.0, true)
            .is_empty()
        {
            MouseTracking::None
        } else if self
            .report(MouseAction::Release, Some(VtButton::Left), 0.0, false)
            .is_empty()
        {
            MouseTracking::X10
        } else if !self
            .report(MouseAction::Motion, None, 0.0, false)
            .is_empty()
        {
            MouseTracking::Any
        } else if !self
            .report(MouseAction::Motion, Some(VtButton::Left), 0.0, true)
            .is_empty()
        {
            MouseTracking::Button
        } else {
            MouseTracking::Normal
        };
        let press = self.report(MouseAction::Press, Some(VtButton::Left), PROBE_X, false);
        MouseModes {
            tracking,
            format: format_of(&press),
        }
    }

    /// The modes alternate scroll reads.
    pub(super) fn alt_scroll_modes(&self, terminal: &Terminal) -> AltScrollModes {
        let modes: InputModes = terminal.input_modes();
        AltScrollModes {
            alternate_screen: modes.alternate_screen,
            mouse_tracking: modes.mouse_tracking,
            alternate_scroll: modes.alternate_scroll,
            cursor_keys_application: modes.cursor_keys,
        }
    }

    /// Ctrl+A with text `a` becomes `CSI 27 ; 5 ; 97 ~` only under modifyOtherKeys state 2.
    fn modify_other_keys_2(&mut self, terminal: &Terminal) -> bool {
        self.key.sync_from_terminal(terminal);
        let event = &mut self.key_event;
        event.set_key(VtKey::Raw(ffi::GHOSTTY_KEY_A));
        event.set_action(VtKeyAction::Press);
        event.set_mods(ffi::GHOSTTY_MODS_CTRL);
        event.set_consumed_mods(0);
        event.set_unshifted_codepoint(u32::from('a'));
        event.set_composing(false);
        event.set_utf8("a");
        let mut buf = [0u8; 32];
        match self.key.encode_into(&self.key_event, &mut buf) {
            Ok(written) => buf
                .get(..written)
                .is_some_and(|out| out.starts_with(b"\x1b[27;")),
            Err(_) => false,
        }
    }

    /// What libghostty's mouse encoder writes for one fixed event on the probe grid.
    fn report(
        &mut self,
        action: MouseAction,
        button: Option<VtButton>,
        x_px: f32,
        any_button_pressed: bool,
    ) -> Vec<u8> {
        let mouse = &mut self.mouse;
        mouse.set_any_button_pressed(any_button_pressed);
        mouse.set_button(button);
        mouse.set_action(action);
        mouse.set_mods(0);
        mouse.set_position(x_px, 0.0);
        let mut buf = [0u8; 64];
        match mouse.encode_into(&mut buf) {
            Ok(written) => buf.get(..written).map(<[u8]>::to_vec).unwrap_or_default(),
            Err(_) => Vec::new(),
        }
    }
}

/// The mouse format that wrote a left press at column 200.
fn format_of(press: &[u8]) -> MouseFormat {
    if press.starts_with(b"\x1b[<") {
        // SGR prints the 1-based cell, SGR-pixels the pixel.
        let x = press.split(|&byte| byte == b';').nth(1);
        if x == Some(&b"201"[..]) {
            MouseFormat::Sgr
        } else {
            MouseFormat::SgrPixels
        }
    } else if press.starts_with(b"\x1b[M") {
        // Three coordinates bytes after the prefix: X10 is one byte each, UTF-8 two for column 200.
        if press.len() == 6 {
            MouseFormat::X10
        } else {
            MouseFormat::Utf8
        }
    } else {
        MouseFormat::Urxvt
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tililix_engine::input::KittyFlags;

    fn terminal(sequence: &[u8]) -> Terminal {
        let mut terminal = Terminal::without_scrollback(24, 80).expect("terminal");
        terminal.feed(sequence);
        terminal
    }

    fn mouse(sequence: &[u8]) -> MouseModes {
        ModeProbe::new().mouse_modes(&terminal(sequence))
    }

    fn keys(sequence: &[u8]) -> KeyModes {
        ModeProbe::new().key_modes(&terminal(sequence))
    }

    #[test]
    fn probe_reads_the_same_modes_libghostty_encodes_with() {
        use MouseFormat::{Sgr, SgrPixels, Urxvt, Utf8, X10 as X10Format};
        use MouseTracking::{Any, Button, Normal, X10};
        let cases: [(&[u8], MouseTracking, MouseFormat); 12] = [
            (b"", MouseTracking::None, X10Format),
            (b"\x1b[?1006h", MouseTracking::None, X10Format),
            (b"\x1b[?9h", X10, X10Format),
            (b"\x1b[?1000h", Normal, X10Format),
            (b"\x1b[?1002h", Button, X10Format),
            (b"\x1b[?1003h", Any, X10Format),
            (b"\x1b[?1000h\x1b[?1005h", Normal, Utf8),
            (b"\x1b[?1000h\x1b[?1006h", Normal, Sgr),
            (b"\x1b[?1000h\x1b[?1015h", Normal, Urxvt),
            (b"\x1b[?1002h\x1b[?1016h", Button, SgrPixels),
            // One value each, last enabled wins, any disable clears (libghostty's rule).
            (
                b"\x1b[?1000h\x1b[?1003h\x1b[?1003l",
                MouseTracking::None,
                X10Format,
            ),
            (b"\x1b[?1000h\x1b[?1006h\x1b[?1015h", Normal, Urxvt),
        ];
        for (sequence, tracking, format) in cases {
            let modes = mouse(sequence);
            assert_eq!(modes.tracking, tracking, "{sequence:?}");
            if tracking != MouseTracking::None {
                assert_eq!(modes.format, format, "{sequence:?}");
            }
        }
        assert_eq!(
            mouse(b"\x1b[?1000h\x1b[?1006h\x1b[?1006l").format,
            X10Format
        );
    }

    /// Catches: a probe that never sees modifyOtherKeys state 2.
    #[test]
    fn modify_other_keys_state_two_is_read_and_state_one_is_not() {
        assert!(keys(b"\x1b[>4;2m").modify_other_keys_2);
        assert!(!keys(b"\x1b[>4;1m").modify_other_keys_2);
        assert!(!keys(b"\x1b[>4;2m\x1b[>4;0m").modify_other_keys_2);
        assert!(!keys(b"").modify_other_keys_2);
    }

    #[test]
    fn a_kitty_flag_hides_modify_other_keys_because_the_kitty_path_wins() {
        let modes = keys(b"\x1b[>4;2m\x1b[>1u");
        assert!(!modes.modify_other_keys_2);
        assert_eq!(modes.kitty, KittyFlags::DISAMBIGUATE);
    }

    #[test]
    fn the_boolean_modes_follow_their_sequences() {
        let modes = keys(b"\x1b[?1h\x1b[?66h\x1b[?67h\x1b[?1035l\x1b[?1036l");
        assert!(modes.cursor_keys_application && modes.keypad_application);
        assert!(modes.backarrow_sends_bs);
        assert!(!modes.ignore_keypad_with_numlock && !modes.alt_sends_escape_prefix);
        assert_eq!(keys(b""), KeyModes::TERMINAL_DEFAULT);
    }

    #[test]
    fn alternate_scroll_modes_follow_the_screen_and_the_wheel_mode() {
        let probe = ModeProbe::new();
        let modes = probe.alt_scroll_modes(&terminal(b"\x1b[?1049h\x1b[?1h"));
        assert!(modes.alternate_screen && modes.alternate_scroll && modes.cursor_keys_application);
        assert!(!modes.mouse_tracking);
        assert!(
            probe
                .alt_scroll_modes(&terminal(b"\x1b[?1000h"))
                .mouse_tracking
        );
    }
}
