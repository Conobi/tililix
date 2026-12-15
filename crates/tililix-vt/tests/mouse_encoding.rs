//! Mouse encoder behaviour at the libghostty-vt boundary.

#![deny(unsafe_code)]

use tililix_vt::{Modifiers, MouseAction, MouseButton, MouseEncoder, Terminal};

/// A drag past the screen's bottom-right corner is reported, clamped onto
/// the last cell, only once the encoder knows a button is held.
#[test]
fn motion_outside_the_screen_is_reported_only_while_a_button_is_held() {
    let mut terminal = Terminal::new(24, 80, 0).expect("terminal");
    terminal.feed(b"\x1b[?1000h\x1b[?1002h\x1b[?1006h");
    let mut encoder = MouseEncoder::new().expect("mouse encoder");
    encoder.sync_from_terminal(&terminal);
    encoder.set_size(640, 384, 8, 16);
    let drag = |encoder: &mut MouseEncoder| {
        encoder
            .encode(
                MouseAction::Motion,
                Some(MouseButton::Left),
                700.0,
                400.0,
                Modifiers::default(),
            )
            .expect("encode")
    };

    assert_eq!(drag(&mut encoder), b"", "no button known to be held");
    encoder.set_any_button_pressed(true);
    encoder.sync_from_terminal(&terminal);
    assert_eq!(drag(&mut encoder), b"\x1b[<32;80;24M");
    encoder.reset();
    encoder.set_any_button_pressed(false);
    assert_eq!(drag(&mut encoder), b"", "cleared again");
}

/// With `track_last_cell`, a second motion inside the same cell is dropped;
/// without it, both are reported.
#[test]
fn track_last_cell_suppresses_a_motion_within_the_same_cell() {
    let mut terminal = Terminal::new(24, 80, 0).expect("terminal");
    terminal.feed(b"\x1b[?1003h\x1b[?1006h");
    let mut encoder = MouseEncoder::new().expect("mouse encoder");
    encoder.sync_from_terminal(&terminal);
    encoder.set_size(640, 384, 8, 16);
    let motion = |encoder: &mut MouseEncoder, x: f32| {
        encoder
            .encode(MouseAction::Motion, None, x, 5.0, Modifiers::default())
            .expect("encode")
    };

    assert_eq!(motion(&mut encoder, 1.0), b"\x1b[<35;1;1M");
    assert_eq!(
        motion(&mut encoder, 2.0),
        b"\x1b[<35;1;1M",
        "reported again by default"
    );

    encoder.set_track_last_cell(true);
    encoder.reset();
    assert_eq!(motion(&mut encoder, 1.0), b"\x1b[<35;1;1M");
    assert_eq!(motion(&mut encoder, 2.0), b"", "same cell");
    assert_eq!(motion(&mut encoder, 9.0), b"\x1b[<35;2;1M", "new cell");
    encoder.reset();
    assert_eq!(
        motion(&mut encoder, 9.0),
        b"\x1b[<35;2;1M",
        "reset forgets the cell"
    );
}
