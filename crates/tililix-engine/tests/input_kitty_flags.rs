//! The Kitty flag rules, flag by flag, and the behaviours kept for libghostty parity.

mod input_kitty_support;

use input_kitty_support::*;
use tililix_engine::input::{encode_key, Key, KeyEvent, KeyModes, KittyFlags, Mods};

fn check(flags: u8, event: &KeyEvent<'_>, want: &[u8]) {
    assert_eq!(run(flags, event), want, "flags {flags:#07b}: {event:?}");
}

/// The ten rows the protocol marks as modifiers, with their numbers.
const MODIFIER_ROWS: [(Key, u32); 10] = [
    (Key::CapsLock, 57358),
    (Key::NumLock, 57360),
    (Key::ShiftLeft, 57441),
    (Key::ControlLeft, 57442),
    (Key::AltLeft, 57443),
    (Key::MetaLeft, 57444),
    (Key::ShiftRight, 57447),
    (Key::ControlRight, 57448),
    (Key::AltRight, 57449),
    (Key::MetaRight, 57450),
];

#[test]
fn a_release_needs_report_events() {
    let events = [
        case(Key::KeyA, NONE, "a", Some('a')),
        case(Key::KeyA, Mods::CTRL, "", Some('a')),
        press(Key::ArrowUp),
        press(Key::Escape),
        press(Key::F5),
        case(Key::Unidentified, NONE, "ü", None),
        press(Key::ShiftLeft),
    ];
    for flags in (1..=EVERYTHING).filter(|f| f & EV == 0) {
        for event in &events {
            check(flags, &released(*event), b"");
        }
    }
    // The rule is not vacuous: with the flag, a modified key answers its release.
    check(
        D | EV,
        &released(case(Key::KeyA, Mods::CTRL, "", Some('a'))),
        b"\x1b[97;5:3u",
    );
    check(D | EV, &released(press(Key::Escape)), b"\x1b[27;1:3u");
}

#[test]
fn a_release_of_enter_tab_or_backspace_needs_report_all() {
    for key in [Key::Enter, Key::Tab, Key::Backspace] {
        for flags in (1..=EVERYTHING).filter(|f| f & EV != 0) {
            let out = run(flags, &released(press(key)));
            if flags & ALL == 0 {
                assert_eq!(out, b"", "{key:?} flags {flags:#07b}");
            } else {
                assert!(!out.is_empty(), "{key:?} flags {flags:#07b}");
            }
        }
    }
}

#[test]
fn a_repeat_is_a_press_unless_events_are_reported() {
    let event = case(Key::KeyA, Mods::SHIFT, "A", Some('a'));
    assert_eq!(run(D, &repeated(event)), run(D, &event));
    check(D, &event, b"\x1b[97;2u");
    check(D | EV, &event, b"\x1b[97;2u");
    check(D | EV, &repeated(event), b"\x1b[97;2:2u");
    check(D | EV, &released(event), b"\x1b[97;2:3u");
}

#[test]
fn the_event_field_forms() {
    let a = case(Key::KeyA, NONE, "", Some('a'));
    // Full form: a press has no event field, a repeat and a release do.
    check(D | EV | ALL, &a, b"\x1b[97u");
    check(D | EV | ALL, &repeated(a), b"\x1b[97;1:2u");
    check(D | EV | ALL, &released(a), b"\x1b[97;1:3u");
    // Short form: libghostty writes the press field as well.
    check(D | EV, &press(Key::ArrowUp), b"\x1b[1;1:1A");
    check(D | EV, &repeated(press(Key::ArrowUp)), b"\x1b[1;1:2A");
    check(
        D | EV,
        &released(case(Key::ArrowUp, Mods::SHIFT, "", None)),
        b"\x1b[1;2:3A",
    );
    // Without report-events neither form has the field.
    check(D, &press(Key::ArrowUp), b"\x1b[A");
    check(D, &case(Key::ArrowUp, Mods::SHIFT, "", None), b"\x1b[1;2A");
}

#[test]
fn the_modifier_parameter_matches_the_formula_for_every_modifier_set() {
    for bits in 0..1024u16 {
        let mods = Mods::from_bits_truncate(bits);
        let p = param(mods);
        let full = if p > 1 {
            format!("\x1b[97;{p}u")
        } else {
            "\x1b[97u".to_owned()
        };
        check(
            D | ALL,
            &case(Key::KeyA, mods, "", Some('a')),
            full.as_bytes(),
        );
        let short = if p > 1 {
            format!("\x1b[1;{p}A")
        } else {
            "\x1b[A".to_owned()
        };
        check(D, &case(Key::ArrowUp, mods, "", None), short.as_bytes());
    }
}

#[test]
fn the_modifier_parameter_reads_all_mods_not_the_effective_ones() {
    // Shift made the text and was consumed; Ctrl was not. The binding decision uses Ctrl
    // alone, the parameter still counts both (1 + shift 1 + ctrl 4).
    let event = KeyEvent {
        consumed_mods: Mods::SHIFT,
        ..case(Key::KeyA, Mods::SHIFT | Mods::CTRL, "A", Some('a'))
    };
    check(D, &event, b"\x1b[97;6u");
}

#[test]
fn modifier_keys_are_sent_only_under_report_all() {
    for (key, code) in MODIFIER_ROWS {
        for flags in 1..=EVERYTHING {
            let out = run(flags, &press(key));
            if flags & ALL == 0 {
                assert_eq!(out, b"", "{key:?} flags {flags:#07b}");
            } else {
                assert_eq!(
                    out,
                    format!("\x1b[{code}u").into_bytes(),
                    "{key:?} {flags:#07b}"
                );
            }
        }
    }
    // Scroll Lock is a plain row: no report-all needed.
    check(D, &press(Key::ScrollLock), b"\x1b[57359u");
    check(
        D | ALL,
        &case(Key::CapsLock, Mods::CAPS_LOCK, "", None),
        b"\x1b[57358;65u",
    );
}

#[test]
fn text_without_binding_modifiers_is_sent_as_is() {
    let a = case(Key::KeyA, NONE, "a", Some('a'));
    check(D, &a, b"a");
    check(D, &repeated(a), b"a");
    check(D | ASC, &a, b"a");
    // Lock bits are not binding modifiers.
    check(
        D,
        &case(Key::KeyA, Mods::CAPS_LOCK | Mods::NUM_LOCK, "a", Some('a')),
        b"a",
    );
    // Shift consumed to make the text: plain text. Not consumed: a modified key.
    let shifted = KeyEvent {
        consumed_mods: Mods::SHIFT,
        ..case(Key::KeyA, Mods::SHIFT, "A", Some('a'))
    };
    check(D, &shifted, b"A");
    check(
        D,
        &case(Key::KeyA, Mods::SHIFT, "A", Some('a')),
        b"\x1b[97;2u",
    );
    // A release is never plain text.
    check(D | EV, &released(a), b"\x1b[97;1:3u");
    check(D | EV, &released(case(Key::KeyA, NONE, "a", None)), b"");
}

#[test]
fn binding_modifiers_make_a_sequence() {
    check(
        D,
        &case(Key::KeyA, Mods::CTRL, "", Some('a')),
        b"\x1b[97;5u",
    );
    check(D, &case(Key::KeyA, Mods::ALT, "", Some('a')), b"\x1b[97;3u");
    check(
        D,
        &case(Key::KeyA, Mods::SUPER, "", Some('a')),
        b"\x1b[97;9u",
    );
    check(
        D,
        &case(Key::KeyA, Mods::CTRL, "a", Some('a')),
        b"\x1b[97;5u",
    );
}

#[test]
fn report_all_sends_every_key_as_a_sequence() {
    let a = case(Key::KeyA, NONE, "a", Some('a'));
    check(D | ALL, &a, b"\x1b[97u");
    check(D | ALL | ASC, &a, b"\x1b[97;;97u");
    check(D | ALL, &press(Key::Enter), b"\x1b[13u");
    check(D | ALL, &press(Key::Tab), b"\x1b[9u");
    check(D | ALL, &press(Key::Backspace), b"\x1b[127u");
    check(
        D | ALL,
        &case(Key::Enter, Mods::SHIFT, "", None),
        b"\x1b[13;2u",
    );
    check(D | ALL, &case(Key::Tab, NONE, "x", None), b"\x1b[9u");
}

#[test]
fn associated_text_is_dropped_when_ctrl_alt_or_super_is_down() {
    for bits in 0..16u16 {
        let mods = Mods::from_bits_truncate(bits);
        let p = param(mods);
        let blocked =
            mods.contains(Mods::CTRL) || mods.contains(Mods::ALT) || mods.contains(Mods::SUPER);
        let want = match (blocked, p > 1) {
            (true, _) => format!("\x1b[97;{p}u"),
            (false, true) => format!("\x1b[97;{p};97u"),
            (false, false) => "\x1b[97;;97u".to_owned(),
        };
        check(
            D | ALL | ASC,
            &case(Key::KeyA, mods, "a", Some('a')),
            want.as_bytes(),
        );
    }
}

#[test]
fn associated_text_is_one_code_per_scalar() {
    check(
        D | ALL | ASC,
        &case(Key::KeyA, NONE, "日本", Some('a')),
        b"\x1b[97;;26085:26412u",
    );
    check(
        D | ALL | ASC,
        &case(Key::KeyA, NONE, "😀", Some('a')),
        b"\x1b[97;;128512u",
    );
    check(
        D | ALL | ASC,
        &case(Key::KeyA, NONE, "e\u{301}", Some('a')),
        b"\x1b[97;;101:769u",
    );
}

#[test]
fn the_alternates_follow_libghosttys_rule() {
    type Row = (Key, Mods, &'static str, Option<char>, &'static [u8]);
    let cases: [Row; 9] = [
        (Key::KeyA, Mods::SHIFT, "A", Some('a'), b"\x1b[97:65;2u"),
        // Not shifted: the text is not reported as an alternate.
        (Key::KeyA, NONE, "a", Some('a'), b"\x1b[97u"),
        (Key::KeyA, NONE, "b", Some('a'), b"\x1b[97u"),
        // Another layout: the base-layout key of the physical key follows.
        (Key::Semicolon, NONE, "ч", Some('ч'), b"\x1b[1095::59u"),
        // Two scalars of text: no base-layout key.
        (Key::Semicolon, NONE, "чч", Some('ч'), b"\x1b[1095u"),
        (
            Key::Semicolon,
            Mods::SHIFT,
            "чч",
            Some('ч'),
            b"\x1b[1095;2u",
        ),
        // No text: the base-layout key alone.
        (Key::KeyJ, Mods::CTRL, "", Some('я'), b"\x1b[1103::106;5u"),
        // A control number has no alternates.
        (Key::Enter, Mods::SHIFT, "", None, b"\x1b[13;2u"),
        // A key with no base character.
        (Key::NumpadComma, NONE, "", Some(','), b"\x1b[44u"),
    ];
    for (key, mods, text, unshifted, want) in cases {
        check(D | ALL | ALT, &case(key, mods, text, unshifted), want);
    }
}

#[test]
fn functional_keys_use_their_row() {
    let cases: [(Key, Mods, &[u8]); 16] = [
        (Key::Insert, NONE, b"\x1b[2~"),
        (Key::Insert, Mods::SHIFT, b"\x1b[2;2~"),
        (Key::Delete, NONE, b"\x1b[3~"),
        (Key::PageUp, NONE, b"\x1b[5~"),
        (Key::F3, NONE, b"\x1b[13~"),
        (Key::F5, NONE, b"\x1b[15~"),
        (Key::F5, Mods::CTRL | Mods::ALT, b"\x1b[15;7~"),
        (Key::ArrowLeft, Mods::CTRL | Mods::ALT, b"\x1b[1;7D"),
        (Key::Home, NONE, b"\x1b[H"),
        (Key::End, Mods::SHIFT, b"\x1b[1;2F"),
        (Key::F1, NONE, b"\x1b[P"),
        (Key::F4, NONE, b"\x1b[S"),
        (Key::F13, NONE, b"\x1b[57376u"),
        (Key::Numpad5, NONE, b"\x1b[57404u"),
        (Key::NumpadEnter, NONE, b"\x1b[57414u"),
        (Key::Escape, NONE, b"\x1b[27u"),
    ];
    for (key, mods, want) in cases {
        check(D, &case(key, mods, "", None), want);
    }
}

#[test]
fn the_short_form_ignores_text_and_alternates() {
    check(
        D | ALL | ALT | ASC,
        &case(Key::ArrowUp, Mods::SHIFT, "x", Some('x')),
        b"\x1b[1;2A",
    );
}

#[test]
fn a_printable_text_on_a_cursor_key_is_sent_as_text_like_libghostty() {
    check(D, &case(Key::ArrowUp, NONE, "x", None), b"x");
}

#[test]
fn tab_with_text_sends_a_tab_like_libghostty() {
    // The plain Tab byte is decided before the plain text: the host sends Tab with empty text.
    check(D, &case(Key::Tab, NONE, "x", None), b"\t");
    check(D, &case(Key::Escape, NONE, "x", None), b"x");
}

#[test]
fn a_key_without_a_row_uses_its_unshifted_scalar() {
    check(
        D,
        &case(Key::KeyA, Mods::CTRL, "", Some('a')),
        b"\x1b[97;5u",
    );
    check(
        D,
        &case(Key::Unidentified, Mods::CTRL, "", Some('x')),
        b"\x1b[120;5u",
    );
    check(D, &case(Key::NumpadComma, NONE, "", Some(',')), b"\x1b[44u");
    check(D, &case(Key::KeyA, Mods::CTRL, "", None), b"");
}

#[test]
fn a_key_without_a_row_and_with_text_sends_the_text_like_libghostty() {
    // The protocol text names `Unidentified`; libghostty sends the text for any key with no row.
    check(D, &case(Key::KeyA, Mods::CTRL, "a", None), b"a");
}

#[test]
fn text_only_events() {
    let text = case(Key::Unidentified, NONE, "ü", None);
    for flags in 1..=EVERYTHING {
        assert_eq!(run(flags, &text), "ü".as_bytes(), "flags {flags:#07b}");
        assert_eq!(
            run(flags, &repeated(text)),
            "ü".as_bytes(),
            "flags {flags:#07b}"
        );
        assert_eq!(run(flags, &released(text)), b"", "flags {flags:#07b}");
        assert_eq!(run(flags, &composing(text)), b"", "flags {flags:#07b}");
    }
}

#[test]
fn composing_sends_only_modifier_rows_and_only_under_report_all() {
    for flags in 1..=EVERYTHING {
        for key in Key::ALL {
            let out = run(flags, &composing(press(key)));
            let row = MODIFIER_ROWS.iter().find(|(k, _)| *k == key);
            match row {
                Some((_, code)) if flags & ALL != 0 => {
                    assert_eq!(
                        out,
                        format!("\x1b[{code}u").into_bytes(),
                        "{key:?} {flags:#07b}"
                    );
                }
                _ => assert_eq!(out, b"", "{key:?} flags {flags:#07b}"),
            }
        }
        // Text during a composition is never sent, whatever the key.
        check(flags, &composing(case(Key::Enter, NONE, "é", None)), b"");
    }
}

#[test]
fn enter_with_text_sends_the_text_and_backspace_with_text_sends_nothing() {
    for flags in 1..=EVERYTHING {
        for mods in [NONE, Mods::CTRL, Mods::SHIFT] {
            check(flags, &case(Key::Enter, mods, "é", None), "é".as_bytes());
            check(flags, &case(Key::Backspace, mods, "é", None), b"");
        }
    }
}

#[test]
fn a_release_of_enter_with_text_repeats_the_text_like_libghostty() {
    // Only reachable with report-all and report-events; the host never attaches text to a release.
    check(
        D | EV | ALL,
        &released(case(Key::Enter, NONE, "é", None)),
        "é".as_bytes(),
    );
}

/// Events that touch every branch of the flow, for the mode-independence checks.
fn sample_events() -> Vec<KeyEvent<'static>> {
    vec![
        case(Key::KeyA, NONE, "a", Some('a')),
        case(Key::KeyA, Mods::CTRL, "", Some('a')),
        case(Key::KeyA, Mods::ALT, "a", Some('a')),
        case(Key::KeyA, Mods::SHIFT, "A", Some('a')),
        case(Key::Digit1, Mods::SHIFT, "!", Some('1')),
        case(Key::Comma, Mods::CTRL, ",", Some(',')),
        case(Key::Space, NONE, " ", Some(' ')),
        case(Key::Space, Mods::CTRL, "", Some(' ')),
        press(Key::Enter),
        press(Key::Backspace),
        press(Key::Tab),
        press(Key::Escape),
        case(Key::Escape, Mods::ALT, "", None),
        press(Key::ArrowUp),
        case(Key::ArrowUp, Mods::CTRL, "", None),
        press(Key::Insert),
        press(Key::F5),
        press(Key::F13),
        press(Key::Numpad5),
        case(Key::Numpad5, NONE, "5", None),
        case(Key::Unidentified, NONE, "ü", None),
        press(Key::ShiftLeft),
        case(Key::Home, Mods::SHIFT, "", None),
        released(case(Key::KeyA, Mods::CTRL, "", Some('a'))),
    ]
}

#[test]
fn the_kitty_path_ignores_the_six_boolean_modes() {
    for flags in 1..=EVERYTHING {
        for event in &sample_events() {
            let want = run(flags, event);
            for bits in 0..64u8 {
                let modes = KeyModes {
                    cursor_keys_application: bits & 1 != 0,
                    keypad_application: bits & 2 != 0,
                    backarrow_sends_bs: bits & 4 != 0,
                    ignore_keypad_with_numlock: bits & 8 != 0,
                    alt_sends_escape_prefix: bits & 16 != 0,
                    modify_other_keys_2: bits & 32 != 0,
                    kitty: KittyFlags::from_bits_truncate(flags),
                };
                let got = encode_key(event, &modes).expect("short text");
                assert_eq!(
                    got.as_slice(),
                    want.as_slice(),
                    "flags {flags:#07b} modes {bits:#08b}: {event:?}"
                );
            }
        }
    }
}

#[test]
fn flags_zero_is_the_legacy_path() {
    let ctrl_a = case(Key::KeyA, Mods::CTRL, "", Some('a'));
    assert_eq!(run(0, &ctrl_a), [0x01]);
    assert_eq!(run(D, &ctrl_a), b"\x1b[97;5u");
}

#[test]
fn side_bits_never_change_the_kitty_output() {
    let events = [
        case(Key::KeyA, NONE, "a", Some('a')),
        case(Key::KeyA, NONE, "", Some('a')),
        press(Key::ArrowUp),
        press(Key::Enter),
        press(Key::ShiftLeft),
    ];
    for flags in 1..=EVERYTHING {
        for binding in 0..16u16 {
            for sides in 1..16u16 {
                let base = Mods::from_bits_truncate(binding);
                let with_sides = Mods::from_bits_truncate(binding | (sides << 6));
                for event in &events {
                    let plain = KeyEvent {
                        mods: base,
                        ..*event
                    };
                    let sided = KeyEvent {
                        mods: with_sides,
                        ..*event
                    };
                    assert_eq!(
                        run(flags, &sided),
                        run(flags, &plain),
                        "flags {flags:#07b} {base:?} {with_sides:?} {event:?}"
                    );
                }
            }
        }
    }
}

#[test]
fn lock_bits_change_only_the_modifier_parameter() {
    // Text stays text under locks; a sequence's parameter grows by 64 and 128.
    check(D, &case(Key::KeyA, Mods::CAPS_LOCK, "a", Some('a')), b"a");
    check(
        D | ALL,
        &case(Key::KeyA, Mods::CAPS_LOCK | Mods::NUM_LOCK, "", Some('a')),
        b"\x1b[97;193u",
    );
}
