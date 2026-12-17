use super::*;
use crate::input::legacy::KeyModes;
use crate::input::mouse::{MouseFormat, MouseModes, MouseTracking};
use crate::parser::{CursorShape, Rgb};
use proptest::prelude::*;
use MouseFormat::{Sgr, SgrPixels, Urxvt, Utf8, X10 as FX};
use MouseTracking::{Any, Button, None as NoTrack, Normal, X10 as TX};

/// The twelve cases of the GTK probe (libghostty's behaviour); the format is asserted when tracking is on.
const CASES: [(&[u8], MouseTracking, MouseFormat); 12] = [
    (b"", NoTrack, FX),
    (b"\x1b[?1006h", NoTrack, FX),
    (b"\x1b[?9h", TX, FX),
    (b"\x1b[?1000h", Normal, FX),
    (b"\x1b[?1002h", Button, FX),
    (b"\x1b[?1003h", Any, FX),
    (b"\x1b[?1000h\x1b[?1005h", Normal, Utf8),
    (b"\x1b[?1000h\x1b[?1006h", Normal, Sgr),
    (b"\x1b[?1000h\x1b[?1015h", Normal, Urxvt),
    (b"\x1b[?1002h\x1b[?1016h", Button, SgrPixels),
    (b"\x1b[?1000h\x1b[?1003h\x1b[?1003l", NoTrack, FX),
    (b"\x1b[?1000h\x1b[?1006h\x1b[?1015h", Normal, Urxvt),
];

fn mouse(bytes: &[u8]) -> MouseModes {
    let mut e = engine(4, 10);
    e.feed(bytes, &mut Effects::new(DrainBudget::DEFAULT));
    e.mouse_modes()
}

#[test]
fn mouse_modes_follow_libghosttys_last_enabled_wins_rule() {
    for (seq, tracking, format) in CASES {
        let m = mouse(seq);
        assert_eq!(m.tracking, tracking, "{seq:?}");
        if tracking != NoTrack {
            assert_eq!(m.format, format, "{seq:?}");
        }
    }
    assert_eq!(mouse(b"\x1b[?1000h\x1b[?1006h\x1b[?1006l").format, FX);
}

#[test]
fn a_restore_goes_through_the_same_rule() {
    assert_eq!(
        mouse(b"\x1b[?1000h\x1b[?1000s\x1b[?1003h\x1b[?1000r").tracking,
        Normal
    );
}

#[test]
fn ris_clears_the_mouse_value() {
    let m = mouse(b"\x1b[?1000h\x1b[?1006h\x1bc");
    assert_eq!((m.tracking, m.format), (NoTrack, FX));
}

#[test]
fn decstr_keeps_the_mouse_value_and_the_mode_bits() {
    let m = mouse(b"\x1b[?1000h\x1b[?1006h\x1b[!p");
    assert_eq!((m.tracking, m.format), (Normal, Sgr));
}

proptest! {
    #[test]
    fn mouse_value_matches_a_model_over_random_mode_sequences(
        ops in proptest::collection::vec((any::<bool>(), 0usize..8), 1..30)
    ) {
        const NUMS: [u16; 8] = [9, 1000, 1002, 1003, 1005, 1006, 1015, 1016];
        let (mut tr, mut fm) = (NoTrack, FX);
        let mut bytes = Vec::new();
        for &(set, i) in &ops {
            bytes.extend(format!("\x1b[?{}{}", NUMS[i], if set { 'h' } else { 'l' }).bytes());
            match (i, set) {
                (0..=3, true) => tr = [TX, Normal, Button, Any][i],
                (0..=3, false) => tr = NoTrack,
                (_, true) => fm = [Utf8, Sgr, Urxvt, SgrPixels][i - 4],
                (_, false) => fm = FX,
            }
        }
        let m = mouse(&bytes);
        prop_assert_eq!(m.tracking, tr);
        if tr != NoTrack {
            prop_assert_eq!(m.format, fm);
        }
    }
}

#[test]
fn key_modes_defaults_equal_terminal_default() {
    assert_eq!(engine(4, 10).key_modes(), KeyModes::TERMINAL_DEFAULT);
}

#[test]
fn keypad_backarrow_and_modify_other_keys_reach_key_modes() {
    let mut e = engine(4, 10);
    e.feed(
        b"\x1b=\x1b[?67h\x1b[>4;2m\x1b[>1u",
        &mut Effects::new(DrainBudget::DEFAULT),
    );
    let k = e.key_modes();
    assert!(k.keypad_application && k.backarrow_sends_bs && k.modify_other_keys_2);
    assert_eq!(k.kitty, e.kitty_flags());
}

#[test]
fn alt_scroll_modes_read_the_screen_and_tracking() {
    let mut e = engine(4, 10);
    let mut fx = Effects::new(DrainBudget::DEFAULT);
    let a = e.alt_scroll_modes();
    assert_eq!((a.alternate_screen, a.mouse_tracking), (false, false));
    e.feed(b"\x1b[?1049h\x1b[?1000h", &mut fx);
    let a = e.alt_scroll_modes();
    assert_eq!((a.alternate_screen, a.mouse_tracking), (true, true));
}

#[test]
fn cursor_getter_is_the_frame_view() {
    let mut e = engine(4, 10);
    e.feed(
        b"\x1b[3 q\x1b]12;rgb:01/02/03\x07\x1b[2;3H",
        &mut Effects::new(DrainBudget::DEFAULT),
    );
    let c = e.cursor();
    assert_eq!(
        (c.row, c.col, c.shape, c.blinking, c.colour),
        (
            1,
            2,
            CursorShape::Underline,
            true,
            Some(Rgb { r: 1, g: 2, b: 3 })
        )
    );
}

#[test]
fn titles_are_stored_raw() {
    let mut e = engine(4, 10);
    e.feed(
        "\x1b]2;a\u{202e}b\x07".as_bytes(),
        &mut Effects::new(DrainBudget::DEFAULT),
    );
    assert_eq!(e.title(), "a\u{202e}b");
}
