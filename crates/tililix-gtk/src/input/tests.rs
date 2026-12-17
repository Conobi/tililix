//! The input object's contracts: the old module's tests on the new path, and the new rules.

use super::*;
use tililix_vt::Terminal;

fn terminal(sequence: &[u8]) -> Terminal {
    let mut terminal = Terminal::without_scrollback(24, 80).expect("terminal");
    terminal.feed(sequence);
    terminal
}

fn none() -> gdk::ModifierType {
    gdk::ModifierType::empty()
}

fn press(
    input: &mut GhosttyInput,
    t: &Terminal,
    keyval: gdk::Key,
    keycode: u32,
    commit: &str,
    composing: bool,
) -> KeyOutcome {
    input.encode_key_press(keyval, keycode, none(), commit, composing, t)
}

#[test]
fn a_letter_encodes_through_a_borrowed_terminal() {
    let t = terminal(b"");
    let mut input = GhosttyInput::new();
    assert_eq!(
        press(&mut input, &t, gdk::Key::a, 38, "", false),
        KeyOutcome::Bytes(b"a".to_vec())
    );
}

/// The encoder reads the terminal's modes during the call.
#[test]
fn application_cursor_mode_reaches_the_key_encoder() {
    let t = terminal(b"\x1b[?1h");
    let mut input = GhosttyInput::new();
    assert_eq!(
        press(&mut input, &t, gdk::Key::Up, 111, "", false),
        KeyOutcome::Bytes(b"\x1bOA".to_vec())
    );
}

#[test]
fn mouse_reports_follow_the_terminal_mode() {
    let t = terminal(b"\x1b[?1000h\x1b[?1006h");
    let mut input = GhosttyInput::new();
    let bytes = input.encode_mouse_button(
        1,
        MouseAction::Press,
        (12.0, 20.0),
        none(),
        &t,
        (640, 384),
        (8, 16),
    );
    assert!(
        bytes.as_deref().is_some_and(|b| b.starts_with(b"\x1b[<0;")),
        "{bytes:?}"
    );
}

/// Under `less --mouse`'s modes (1000, 1002, 1006) motion reports only a button still held:
/// not one already released, and never the wheel.
#[test]
fn button_event_tracking_reports_motion_only_while_a_button_is_held() {
    let t = terminal(b"\x1b[?1000h\x1b[?1002h\x1b[?1006h");
    let mut input = GhosttyInput::new();
    let (screen, cell) = ((640, 384), (8, 16));
    let button = |input: &mut GhosttyInput, action| {
        input.encode_mouse_button(1, action, (12.0, 20.0), none(), &t, screen, cell)
    };
    button(&mut input, MouseAction::Press);
    button(&mut input, MouseAction::Release);
    let motion = |input: &mut GhosttyInput, x| {
        input.encode_mouse_motion((x, 20.0), none(), &t, screen, cell)
    };
    assert_eq!(motion(&mut input, 40.0), None, "after a click");
    input.encode_scroll(-1.0, (12.0, 20.0), none(), &t, true, screen, cell);
    assert_eq!(motion(&mut input, 60.0), None, "after a wheel step");
    button(&mut input, MouseAction::Press);
    assert_eq!(
        motion(&mut input, 80.0).as_deref(),
        Some(&b"\x1b[<32;11;2M"[..]),
        "a drag"
    );
}

/// A drag past the pane's bottom-right edge still reports, on the last cell; with no button
/// held, motion there reports nothing.
#[test]
fn a_drag_past_the_pane_edge_reports_only_while_a_button_is_held() {
    let t = terminal(b"\x1b[?1000h\x1b[?1002h\x1b[?1006h");
    let mut input = GhosttyInput::new();
    let (screen, cell) = ((640, 384), (8, 16));
    let button = |input: &mut GhosttyInput, action| {
        input.encode_mouse_button(1, action, (12.0, 20.0), none(), &t, screen, cell)
    };
    let past = |input: &mut GhosttyInput| {
        input.encode_mouse_motion((700.0, 400.0), none(), &t, screen, cell)
    };
    assert_eq!(past(&mut input), None, "no button held");
    button(&mut input, MouseAction::Press);
    assert_eq!(
        past(&mut input).as_deref(),
        Some(&b"\x1b[<32;80;24M"[..]),
        "a drag out of the pane"
    );
    button(&mut input, MouseAction::Release);
    assert_eq!(past(&mut input), None, "after the release");
}

/// The text the input method committed for a key is the key's text, not the keyval's character.
#[test]
fn an_im_commit_replaces_the_keyval_text() {
    let t = terminal(b"");
    let mut input = GhosttyInput::new();
    assert_eq!(
        press(&mut input, &t, gdk::Key::e, 26, "é", false),
        KeyOutcome::Bytes("é".as_bytes().to_vec())
    );
}

/// While the input method composes, a key sends nothing: no sequence and no raw-text fallback.
#[test]
fn a_key_typed_while_composing_sends_nothing() {
    let t = terminal(b"");
    let mut input = GhosttyInput::new();
    assert_eq!(
        press(&mut input, &t, gdk::Key::a, 38, "", true),
        KeyOutcome::Nothing
    );
}

#[test]
fn composing_events_carry_empty_text() {
    let t = terminal(b"\x1b[>31u");
    let mut input = GhosttyInput::new();
    let outcome = press(&mut input, &t, gdk::Key::a, 38, "é", true);
    if let KeyOutcome::Bytes(bytes) = &outcome {
        assert!(
            !bytes.windows(3).any(|w| w == b"233"),
            "the preedit text leaked: {bytes:?}"
        );
    }
    let outcome = press(&mut input, &t, gdk::Key::b, 56, "a\nb", true);
    assert_ne!(
        outcome,
        KeyOutcome::Paste("a\nb".into()),
        "a preedit is never classified"
    );
}

/// A commit longer than the encoder's 128-byte limit arrives whole, as plain text.
#[test]
fn a_commit_longer_than_the_limit_is_sent_as_text() {
    let t = terminal(b"");
    let mut input = GhosttyInput::new();
    let commit = "語".repeat(100);
    assert_eq!(
        press(&mut input, &t, gdk::Key::a, 38, &commit, false),
        KeyOutcome::Bytes(commit.into_bytes())
    );
}

/// A function key keeps its own bytes; the long text is not typed for an arrow key.
/// Catches: the function-key branch of `long_text` falling through to typed text.
#[test]
fn a_long_commit_with_an_arrow_key_keeps_the_arrow() {
    let t = terminal(b"");
    let mut input = GhosttyInput::new();
    assert_eq!(
        press(&mut input, &t, gdk::Key::Up, 111, &"x".repeat(200), false),
        KeyOutcome::Bytes(b"\x1b[A".to_vec())
    );
}

/// A key that confirms a composition is consumed by the input method: whatever the commit's
/// length and the Kitty flags, the commit is delivered as typed text and nothing else, unless
/// the frame reports the associated text (flags 16 and 8), where the frame carries it.
/// Catches: the commit vanishing behind the key's own bytes, or a key following the commit.
#[test]
fn a_commit_with_a_confirming_key_is_delivered_as_text_at_every_length() {
    for sequence in [&b""[..], b"\x1b[>1u", b"\x1b[>9u", b"\x1b[>31u"] {
        let t = terminal(sequence);
        let mut input = GhosttyInput::new();
        for (keyval, keycode) in CONFIRMING_KEYS {
            for commit in ["語".repeat(3), "語".repeat(100)] {
                let outcome = press(&mut input, &t, keyval, keycode, &commit, false);
                let delivered = super::reviewed::delivered_new(&outcome, &commit);
                let carried_by_frame = sequence == b"\x1b[>31u"
                    && commit.len() == 9
                    && matches!(
                        keyval,
                        gdk::Key::Escape | gdk::Key::Tab | gdk::Key::KP_Enter
                    );
                if carried_by_frame {
                    let KeyOutcome::Bytes(bytes) = outcome else {
                        panic!("a frame");
                    };
                    assert!(bytes.starts_with(b"\x1b[") && bytes.ends_with(b"u"));
                    continue;
                }
                assert_eq!(
                    delivered,
                    super::reviewed::Delivered::Typed(commit.clone().into_bytes()),
                    "{:?} {} bytes {sequence:?}",
                    keyval.name(),
                    commit.len()
                );
            }
        }
    }
}

const CONFIRMING_KEYS: [(gdk::Key, u32); 5] = [
    (gdk::Key::Return, 36),
    (gdk::Key::KP_Enter, 104),
    (gdk::Key::Escape, 9),
    (gdk::Key::Tab, 23),
    (gdk::Key::BackSpace, 22),
];

/// The 9 short-commit cases libghostty lost, each with the bytes it sent and the bytes now sent.
/// Catches: a case drifting back to the key's own bytes, or the old bytes changing under it.
#[test]
fn the_cases_that_lost_a_short_commit_are_pinned_old_and_new() {
    use super::reference::ReferenceInput;
    let commit = "語語語";
    let kitty_9 = &b"\x1b[>9u"[..];
    let kitty_31 = &b"\x1b[>31u"[..];
    let cases: [(gdk::Key, u32, &[u8], &[u8]); 9] = [
        (gdk::Key::KP_Enter, 104, b"", b"\r"),
        (gdk::Key::Tab, 23, b"", b"\t"),
        (gdk::Key::Tab, 23, b"\x1b[>1u", b"\t"),
        (gdk::Key::KP_Enter, 104, kitty_9, b"\x1b[57414u"),
        (gdk::Key::Escape, 9, kitty_9, b"\x1b[27u"),
        (gdk::Key::Tab, 23, kitty_9, b"\x1b[9u"),
        (
            gdk::Key::KP_Enter,
            104,
            kitty_31,
            b"\x1b[57414;;35486:35486:35486u",
        ),
        (
            gdk::Key::Escape,
            9,
            kitty_31,
            b"\x1b[27;;35486:35486:35486u",
        ),
        (gdk::Key::Tab, 23, kitty_31, b"\x1b[9;;35486:35486:35486u"),
    ];
    for (keyval, keycode, sequence, old_bytes) in cases {
        let t = terminal(sequence);
        let old =
            ReferenceInput::new().encode_key_press(keyval, keycode, none(), commit, false, &t);
        let new = press(&mut GhosttyInput::new(), &t, keyval, keycode, commit, false);
        let name = keyval.name();
        let carried = sequence == kitty_31;
        assert_eq!(old.as_deref(), Some(old_bytes), "old {name:?} {sequence:?}");
        if carried {
            // Associated text: the frame already carries the commit, nothing changes.
            assert_eq!(new, KeyOutcome::Bytes(old_bytes.to_vec()), "{name:?}");
        } else {
            assert_eq!(
                new,
                KeyOutcome::Bytes(commit.as_bytes().to_vec()),
                "{name:?} {sequence:?}"
            );
        }
    }
}

/// Under a Kitty flag a text-only event is the text itself, even with report-all (`CSI u` frames
/// are for keys, not for text): the pieces concatenate to the commit, as before the switch.
#[test]
fn a_long_commit_under_kitty_flags_is_sent_as_text() {
    let commit = "語".repeat(50);
    let mut input = GhosttyInput::new();
    for (sequence, keyval, keycode) in [
        (&b"\x1b[>1u"[..], gdk::Key::a, 38),
        (&b"\x1b[>25u"[..], gdk::Key::b, 56),
    ] {
        let t = terminal(sequence);
        assert_eq!(
            press(&mut input, &t, keyval, keycode, &commit, false),
            KeyOutcome::Bytes(commit.clone().into_bytes()),
            "{sequence:?}"
        );
    }
}

#[test]
fn a_megabyte_commit_is_bounded() {
    let t = terminal(b"\x1b[>31u");
    let mut input = GhosttyInput::new();
    let commit = "a".repeat(1 << 20);
    let KeyOutcome::Bytes(bytes) = press(&mut input, &t, gdk::Key::a, 38, &commit, false) else {
        panic!("bytes");
    };
    assert!(bytes.len() <= 6 * commit.len(), "{}", bytes.len());
}

/// Backspace with a short commit encodes to nothing, and the widget then types the commit
/// itself (`keys.rs`, `Nothing => commit_text`): the encoder never returns raw text, the widget
/// does. A release and a composing event never fail, and only a live press over the limit is
/// an error the host handles by sending the text in pieces.
#[test]
fn the_encoder_returns_no_raw_text_and_only_an_overlong_press_is_handled_by_the_host() {
    let t = terminal(b"");
    let mut input = GhosttyInput::new();
    assert_eq!(
        press(&mut input, &t, gdk::Key::BackSpace, 22, "é", false),
        KeyOutcome::Nothing
    );
    let long = "x".repeat(300);
    assert_eq!(
        press(&mut input, &t, gdk::Key::c, 54, &long, true),
        KeyOutcome::Nothing
    );
    assert_eq!(
        input.encode_key_release(gdk::Key::c, 54, none(), false, &t),
        None
    );
    assert_eq!(
        press(&mut input, &t, gdk::Key::d, 40, &long, false),
        KeyOutcome::Bytes(long.into_bytes())
    );
}

/// Catches: the key path classifying text but not handing a paste outcome back.
#[test]
fn commit_with_newline_is_paste() {
    let t = terminal(b"");
    let mut input = GhosttyInput::new();
    assert_eq!(
        press(&mut input, &t, gdk::Key::a, 38, "a\nb", false),
        KeyOutcome::Paste("a\nb".into())
    );
}

/// The key press is a press whatever its outcome: the later release encodes nothing and the
/// next press of the same key is a repeat.
#[test]
fn the_pressed_set_is_updated_before_the_outcome_is_known() {
    let t = terminal(b"");
    let mut input = GhosttyInput::new();
    press(&mut input, &t, gdk::Key::a, 38, "a\n", false);
    assert!(input.pressed_keys.contains(&38));
    assert_eq!(
        input.encode_key_release(gdk::Key::a, 38, none(), false, &t),
        None
    );
    assert!(!input.pressed_keys.contains(&38));
}

#[test]
fn a_commit_with_controls_never_reaches_the_encoder() {
    let t = terminal(b"");
    let mut input = GhosttyInput::new();
    let KeyOutcome::Bytes(bytes) = press(&mut input, &t, gdk::Key::e, 26, "a\x1b[2Jb", false)
    else {
        panic!("clean text is bytes");
    };
    assert_eq!(bytes, b"a[2Jb");
}

#[test]
fn a_release_without_a_press_is_harmless() {
    let t = terminal(b"\x1b[?1000h\x1b[?1006h");
    let mut input = GhosttyInput::new();
    input.forget_button(7);
    input.forget_button(40);
    let bytes = input.encode_mouse_button(
        2,
        MouseAction::Release,
        (5.0, 5.0),
        none(),
        &t,
        (640, 384),
        (8, 16),
    );
    assert!(bytes.is_some_and(|b| b.ends_with(b"m")));
}

#[test]
fn the_pointer_survives_hostile_coordinates() {
    let t = terminal(b"\x1b[?1003h\x1b[?1006h");
    let mut input = GhosttyInput::new();
    for (x, y) in [
        (f64::NAN, 1.0),
        (1.0, f64::NAN),
        (f64::INFINITY, f64::NEG_INFINITY),
        (1e300, -1e300),
        (f64::MAX, f64::MIN),
    ] {
        let _ = input.encode_mouse_motion((x, y), none(), &t, (640, 384), (8, 16));
    }
    assert_eq!(
        input.encode_mouse_motion((f64::NAN, 1.0), none(), &t, (640, 384), (8, 16)),
        None
    );
    assert!(
        input
            .encode_mouse_motion((0.0, 0.0), none(), &t, (640, 384), (0, 16))
            .is_none(),
        "a zero cell"
    );
}

#[test]
fn a_wheel_flood_is_bounded() {
    let t = terminal(b"\x1b[?1049h");
    let mut input = GhosttyInput::new();
    let keys = input
        .alternate_scroll_keys(isize::MAX, &t)
        .expect("alternate scroll applies");
    assert_eq!(keys.len(), 64 * 3);
    let keys = input
        .alternate_scroll_keys(isize::MIN, &t)
        .expect("alternate scroll applies");
    assert_eq!(keys.len(), 64 * 3);
}

/// Repeat detection is unchanged: the second press of a held key is a repeat, which Kitty
/// reports as event type 2 when flag 2 is on.
#[test]
fn a_held_key_repeats() {
    let t = terminal(b"\x1b[>11u");
    let mut input = GhosttyInput::new();
    let first = press(&mut input, &t, gdk::Key::Up, 111, "", false);
    let second = press(&mut input, &t, gdk::Key::Up, 111, "", false);
    assert_ne!(first, second, "press and repeat differ under flag 2");
}

/// Informational only: nanoseconds per key press on the new and the old path.
#[test]
#[ignore = "informational timing, run in release with --nocapture"]
fn key_press_cost_is_informational() {
    let t = terminal(b"");
    let mut new = GhosttyInput::new();
    let mut old = super::reference::ReferenceInput::new();
    let n = 100_000u32;
    let start = std::time::Instant::now();
    for _ in 0..n {
        let _ = new.encode_key_press(gdk::Key::a, 38, none(), "", false, &t);
        let _ = new.encode_key_release(gdk::Key::a, 38, none(), false, &t);
    }
    let engine = start.elapsed();
    let start = std::time::Instant::now();
    for _ in 0..n {
        let _ = old.encode_key_press(gdk::Key::a, 38, none(), "", false, &t);
        let _ = old.encode_key_release(gdk::Key::a, 38, none(), false, &t);
    }
    let reference = start.elapsed();
    println!(
        "per press+release: engine {} ns, libghostty {} ns",
        engine.as_nanos() / u128::from(n),
        reference.as_nanos() / u128::from(n)
    );
}
