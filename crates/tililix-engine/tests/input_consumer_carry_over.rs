//! The key and mouse cases of `tililix-vt`'s `key_encoding` and `mouse_encoding`, on the engine's
//! encoders, with the modes of a freshly reset terminal. The originals stay until libghostty goes.

use tililix_engine::input::{
    encode_key, encode_mouse, Key, KeyEvent, KeyModes, KeyText, Mods, MouseButton, MouseEvent,
    MouseFormat, MouseGeometry, MouseKind, MouseModes, MouseState, MouseTracking,
};

fn keys(key: Key, mods: Mods, text: &str) -> Vec<u8> {
    let unshifted = text.chars().next();
    let event = KeyEvent {
        text: KeyText::new(text).expect("no control scalar"),
        unshifted,
        mods,
        ..KeyEvent::new(key)
    };
    encode_key(&event, &KeyModes::TERMINAL_DEFAULT)
        .expect("short text")
        .as_slice()
        .to_vec()
}

fn plain(key: Key) -> Vec<u8> {
    keys(key, Mods::default(), "")
}

#[test]
fn enter_backspace_tab_escape_and_space_send_their_bytes() {
    assert_eq!(plain(Key::Enter), b"\r");
    assert_eq!(plain(Key::Backspace), b"\x7f");
    assert_eq!(plain(Key::Tab), b"\t");
    assert_eq!(plain(Key::Escape), b"\x1b");
    assert_eq!(keys(Key::Space, Mods::default(), " "), b" ");
}

#[test]
fn every_letter_and_digit_types_itself() {
    let letters = [
        Key::KeyA,
        Key::KeyB,
        Key::KeyC,
        Key::KeyD,
        Key::KeyE,
        Key::KeyF,
        Key::KeyG,
        Key::KeyH,
        Key::KeyI,
        Key::KeyJ,
        Key::KeyK,
        Key::KeyL,
        Key::KeyM,
        Key::KeyN,
        Key::KeyO,
        Key::KeyP,
        Key::KeyQ,
        Key::KeyR,
        Key::KeyS,
        Key::KeyT,
        Key::KeyU,
        Key::KeyV,
        Key::KeyW,
        Key::KeyX,
        Key::KeyY,
        Key::KeyZ,
    ];
    for (key, ch) in letters.into_iter().zip('a'..='z') {
        assert_eq!(
            keys(key, Mods::default(), &ch.to_string()),
            ch.to_string().into_bytes()
        );
    }
    let digits = [
        Key::Digit0,
        Key::Digit1,
        Key::Digit2,
        Key::Digit3,
        Key::Digit4,
        Key::Digit5,
        Key::Digit6,
        Key::Digit7,
        Key::Digit8,
        Key::Digit9,
    ];
    for (key, ch) in digits.into_iter().zip('0'..='9') {
        assert_eq!(
            keys(key, Mods::default(), &ch.to_string()),
            ch.to_string().into_bytes()
        );
    }
}

#[test]
fn symbols_type_themselves() {
    let cases = [
        (Key::Minus, "-"),
        (Key::Equal, "="),
        (Key::BracketLeft, "["),
        (Key::BracketRight, "]"),
        (Key::Backslash, "\\"),
        (Key::Semicolon, ";"),
        (Key::Quote, "'"),
        (Key::Comma, ","),
        (Key::Period, "."),
        (Key::Slash, "/"),
        (Key::Backquote, "`"),
    ];
    for (key, text) in cases {
        assert_eq!(keys(key, Mods::default(), text), text.as_bytes());
    }
}

#[test]
fn arrows_home_end_and_delete_send_csi() {
    assert_eq!(plain(Key::ArrowUp), b"\x1b[A");
    assert_eq!(plain(Key::ArrowDown), b"\x1b[B");
    assert_eq!(plain(Key::ArrowRight), b"\x1b[C");
    assert_eq!(plain(Key::ArrowLeft), b"\x1b[D");
    assert_eq!(plain(Key::Home), b"\x1b[H");
    assert_eq!(plain(Key::End), b"\x1b[F");
    assert_eq!(plain(Key::Delete), b"\x1b[3~");
}

#[test]
fn control_c_and_control_d_are_etx_and_eot() {
    assert_eq!(keys(Key::KeyC, Mods::CTRL, ""), [0x03]);
    assert_eq!(keys(Key::KeyD, Mods::CTRL, ""), [0x04]);
}

#[test]
fn modifier_only_keys_send_nothing() {
    for key in [
        Key::ShiftLeft,
        Key::ShiftRight,
        Key::ControlLeft,
        Key::ControlRight,
        Key::AltLeft,
        Key::AltRight,
    ] {
        assert!(plain(key).is_empty(), "{key:?}");
    }
}

#[test]
fn function_keys_send_ss3_then_csi_tilde() {
    let ss3 = [
        (Key::F1, b'P'),
        (Key::F2, b'Q'),
        (Key::F3, b'R'),
        (Key::F4, b'S'),
    ];
    for (key, last) in ss3 {
        assert_eq!(plain(key), [0x1b, b'O', last], "{key:?}");
    }
    let tilde = [
        (Key::F5, "15"),
        (Key::F6, "17"),
        (Key::F7, "18"),
        (Key::F8, "19"),
        (Key::F9, "20"),
        (Key::F10, "21"),
        (Key::F11, "23"),
        (Key::F12, "24"),
    ];
    for (key, code) in tilde {
        assert_eq!(plain(key), format!("\x1b[{code}~").into_bytes(), "{key:?}");
    }
}

/// An unidentified key with text types the text: an input-method commit has no key of its own.
#[test]
fn an_unidentified_key_with_text_types_the_text() {
    assert_eq!(
        keys(Key::Unidentified, Mods::default(), "é"),
        "é".as_bytes()
    );
    assert_eq!(
        keys(Key::Unidentified, Mods::default(), "語語"),
        "語語".as_bytes()
    );
}

fn motion(state: &mut MouseState, x: f32, tracking: MouseTracking, held: bool) -> Vec<u8> {
    let modes = MouseModes {
        tracking,
        format: MouseFormat::Sgr,
    };
    let geometry = MouseGeometry::new(640, 384, 8, 16).expect("a real cell size");
    let kind = MouseKind::Motion(held.then_some(MouseButton::Left));
    let event = MouseEvent {
        kind,
        mods: Mods::default(),
        x,
        y: 5.0,
    };
    encode_mouse(&event, modes, geometry, state)
        .as_slice()
        .to_vec()
}

/// Outside the screen only a held button makes motion report, on the nearest cell.
#[test]
fn motion_outside_the_screen_is_reported_only_while_a_button_is_held() {
    let mut state = MouseState::new();
    assert!(motion(&mut state, 700.0, MouseTracking::Any, false).is_empty());
    let mut state = MouseState::new();
    let geometry = MouseGeometry::new(640, 384, 8, 16).expect("a real cell size");
    let modes = MouseModes {
        tracking: MouseTracking::Button,
        format: MouseFormat::Sgr,
    };
    let press = MouseEvent {
        kind: MouseKind::Press(MouseButton::Left),
        mods: Mods::default(),
        x: 12.0,
        y: 20.0,
    };
    encode_mouse(&press, modes, geometry, &mut state);
    let drag = MouseEvent {
        kind: MouseKind::Motion(Some(MouseButton::Left)),
        mods: Mods::default(),
        x: 700.0,
        y: 400.0,
    };
    assert_eq!(
        encode_mouse(&drag, modes, geometry, &mut state).as_slice(),
        b"\x1b[<32;80;24M"
    );
}

/// The engine always deduplicates a motion into the cell of the last report (SGR-pixels
/// excepted); the old encoder did so only when asked, and the host forgets the cell each event.
#[test]
fn a_motion_within_the_same_cell_is_dropped_until_reset() {
    let mut state = MouseState::new();
    assert_eq!(
        motion(&mut state, 1.0, MouseTracking::Any, false),
        b"\x1b[<35;1;1M"
    );
    assert!(
        motion(&mut state, 2.0, MouseTracking::Any, false).is_empty(),
        "same cell"
    );
    assert_eq!(
        motion(&mut state, 9.0, MouseTracking::Any, false),
        b"\x1b[<35;2;1M",
        "new cell"
    );
    state.reset();
    assert_eq!(
        motion(&mut state, 9.0, MouseTracking::Any, false),
        b"\x1b[<35;2;1M",
        "reset forgets the cell"
    );
}
