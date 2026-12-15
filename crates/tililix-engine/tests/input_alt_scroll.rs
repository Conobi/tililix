//! Alternate scroll (mode 1007): the wheel as cursor keys on the alternate screen.

mod input_support;

use proptest::prelude::*;
use tililix_engine::input::mouse::{alternate_scroll, AltScrollModes, MAX_ALT_SCROLL_KEYS};

const ON: AltScrollModes = AltScrollModes {
    alternate_screen: true,
    mouse_tracking: false,
    alternate_scroll: true,
    cursor_keys_application: false,
};

fn keys(lines: i32, modes: AltScrollModes) -> Option<Vec<u8>> {
    alternate_scroll(lines, modes).map(|b| b.as_slice().to_vec())
}

#[test]
fn a_wheel_turn_up_is_cursor_up_keys() {
    assert_eq!(keys(-3, ON).as_deref(), Some(&b"\x1b[A\x1b[A\x1b[A"[..]));
}

#[test]
fn a_wheel_turn_down_is_cursor_down_keys() {
    assert_eq!(keys(3, ON).as_deref(), Some(&b"\x1b[B\x1b[B\x1b[B"[..]));
}

#[test]
fn application_cursor_mode_turns_the_wheel_into_ss3_keys() {
    let app = AltScrollModes {
        cursor_keys_application: true,
        ..ON
    };
    assert_eq!(keys(-2, app).as_deref(), Some(&b"\x1bOA\x1bOA"[..]));
    assert_eq!(keys(1, app).as_deref(), Some(&b"\x1bOB"[..]));
}

#[test]
fn it_applies_only_on_the_alternate_screen_without_tracking_and_with_1007() {
    for screen in [false, true] {
        for tracking in [false, true] {
            for scroll in [false, true] {
                for decckm in [false, true] {
                    let m = AltScrollModes {
                        alternate_screen: screen,
                        mouse_tracking: tracking,
                        alternate_scroll: scroll,
                        cursor_keys_application: decckm,
                    };
                    assert_eq!(keys(1, m).is_some(), screen && !tracking && scroll, "{m:?}");
                }
            }
        }
    }
}

#[test]
fn a_zero_turn_is_handled_and_sends_nothing() {
    assert_eq!(keys(0, ON).as_deref(), Some(&b""[..]));
}

#[test]
fn alternate_scroll_count_is_capped() {
    for lines in [i32::MIN, i32::MAX, -65, 65, -1_000_000, 1_000_000] {
        let out = keys(lines, ON).expect("applies");
        assert_eq!(out.len(), MAX_ALT_SCROLL_KEYS * 3, "{lines}");
        assert_eq!(out.len(), 192);
    }
    assert_eq!(keys(64, ON).expect("applies").len(), 192);
    assert_eq!(keys(63, ON).expect("applies").len(), 189);
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(input_support::cases()))]

    #[test]
    fn the_output_is_whole_keys_of_one_direction(lines in any::<i32>(), application in any::<bool>()) {
        let m = AltScrollModes { cursor_keys_application: application, ..ON };
        let out = keys(lines, m).expect("applies");
        let n = (lines.unsigned_abs() as usize).min(MAX_ALT_SCROLL_KEYS);
        let key: &[u8] = match (lines < 0, application) {
            (true, false) => b"\x1b[A",
            (false, false) => b"\x1b[B",
            (true, true) => b"\x1bOA",
            (false, true) => b"\x1bOB",
        };
        prop_assert_eq!(out, key.repeat(n));
    }
}
