//! The engine's mouse encoder against libghostty's, byte for byte, on random event sequences.
//!
//! The oracle runs with its motion deduplication on, so every event is compared, drops included.
//!
//! Excluded by construction (reviewed differences): NaN positions, zero cell sizes,
//! alternate-scroll counts above 64, and positions of 1e20 pixels or more, where libghostty's
//! float-to-int conversion is undefined (see `huge_positions_are_clamped_by_the_engine`).
//! The one difference that is compared in a weaker way is a UTF-8 coordinate above 2014: the
//! engine clamps it to two bytes (xterm's limit), libghostty writes a longer scalar.

use tililix_engine::input::mouse::{
    alternate_scroll, encode_mouse, AltScrollModes, MouseButton as B, MouseEvent, MouseFormat as F,
    MouseGeometry, MouseKind, MouseModes, MouseState, MouseTracking as T,
};
use tililix_engine::input::Mods;
use tililix_vt::{ffi, MouseAction, MouseButton as VtButton, MouseEncoder, Terminal};

/// The last geometry has more than 2014 columns and rows of 1 pixel, so UTF-8 and X10 clamps
/// are reached by positions that stay finite and small.
const GEOMETRIES: [(u32, u32, u32, u32); 5] = [
    (640, 384, 8, 16),
    (1000, 1000, 1, 1),
    (801, 603, 9, 17),
    (10, 10, 2, 2),
    (5000, 4000, 1, 1),
];

/// Shared by every geometry; each also gets its own screen edges (see `positions`).
const POSITIONS: &[f32] = &[
    -20.0,
    -1.0,
    -0.5,
    0.0,
    0.5,
    1.0,
    7.9,
    8.0,
    12.5,
    221.0,
    222.0,
    223.0,
    224.0,
    300.0,
    639.9,
    640.0,
    641.0,
    700.0,
    999.0,
    1000.0,
    2013.0,
    2014.0,
    2015.0,
    2100.0,
    4999.0,
    5000.0,
    5001.0,
    f32::MIN_POSITIVE,
    -f32::MIN_POSITIVE,
    60000.0,
    -60000.0,
];

/// The shared positions plus the exact screen edges of one geometry, and one pixel inside them.
fn positions(sw: u32, sh: u32) -> Vec<f32> {
    let mut all = POSITIONS.to_vec();
    for edge in [sw, sh] {
        all.extend([edge as f32 - 1.0, edge as f32, edge as f32 + 1.0]);
    }
    all
}

const BUTTONS: [B; 12] = [
    B::Unknown,
    B::Left,
    B::Middle,
    B::Right,
    B::Four,
    B::Five,
    B::Six,
    B::Seven,
    B::Eight,
    B::Nine,
    B::Ten,
    B::Eleven,
];

const TRACKINGS: [T; 5] = [T::None, T::X10, T::Normal, T::Button, T::Any];
const FORMATS: [F; 5] = [F::X10, F::Utf8, F::Sgr, F::Urxvt, F::SgrPixels];

/// xorshift64: deterministic, no dependency.
struct Rng(u64);

impl Rng {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % n as u64) as usize
    }
}

/// Mapped by name: the C enum numbers right and middle the other way round from the wire.
fn oracle_button(b: B) -> i32 {
    match b {
        B::Unknown => ffi::GHOSTTY_MOUSE_BUTTON_UNKNOWN,
        B::Left => ffi::GHOSTTY_MOUSE_BUTTON_LEFT,
        B::Middle => ffi::GHOSTTY_MOUSE_BUTTON_MIDDLE,
        B::Right => ffi::GHOSTTY_MOUSE_BUTTON_RIGHT,
        B::Four => ffi::GHOSTTY_MOUSE_BUTTON_FOUR,
        B::Five => ffi::GHOSTTY_MOUSE_BUTTON_FIVE,
        B::Six => ffi::GHOSTTY_MOUSE_BUTTON_SIX,
        B::Seven => ffi::GHOSTTY_MOUSE_BUTTON_SEVEN,
        B::Eight => ffi::GHOSTTY_MOUSE_BUTTON_EIGHT,
        B::Nine => ffi::GHOSTTY_MOUSE_BUTTON_NINE,
        B::Ten => ffi::GHOSTTY_MOUSE_BUTTON_TEN,
        B::Eleven => ffi::GHOSTTY_MOUSE_BUTTON_ELEVEN,
    }
}

/// The DECSET sequence of a tracking mode and of a format (a format needs a fresh terminal:
/// libghostty keeps one format, the last set).
fn decset(tracking: T, format: F) -> Vec<u8> {
    let t = match tracking {
        T::None => "",
        T::X10 => "\x1b[?9h",
        T::Normal => "\x1b[?1000h",
        T::Button => "\x1b[?1002h",
        T::Any => "\x1b[?1003h",
    };
    let f = match format {
        F::X10 => "",
        F::Utf8 => "\x1b[?1005h",
        F::Sgr => "\x1b[?1006h",
        F::Urxvt => "\x1b[?1015h",
        F::SgrPixels => "\x1b[?1016h",
    };
    format!("{t}{f}").into_bytes()
}

/// Returns how many events were compared byte for byte and how many hit the UTF-8 clamp.
fn run_sequences(
    tracking: T,
    format: F,
    geometry: (u32, u32, u32, u32),
    sequences: usize,
    rng: &mut Rng,
) -> (u64, u64) {
    let (mut compared, mut clamped) = (0_u64, 0_u64);
    let (sw, sh, cw, ch) = geometry;
    let geo = MouseGeometry::new(sw, sh, cw, ch).expect("non-zero cells");
    let modes = MouseModes { tracking, format };
    let places = positions(sw, sh);
    let mut terminal = Terminal::without_scrollback(24, 80).expect("terminal");
    terminal.feed(&decset(tracking, format));
    for sequence in 0..sequences {
        let mut oracle = MouseEncoder::new().expect("mouse encoder");
        oracle.sync_from_terminal(&terminal);
        oracle.set_size(sw, sh, cw, ch);
        oracle.set_track_last_cell(true);
        oracle.reset();
        let mut state = MouseState::default();
        let mut held = 0_u16;
        for step in 0..60 {
            let b = BUTTONS[rng.below(12)];
            let kind = match rng.below(4) {
                0 => MouseKind::Press(b),
                1 => MouseKind::Release(b),
                2 => MouseKind::Motion(Some(b)),
                _ => MouseKind::Motion(None),
            };
            // Every modifier bit libghostty has (shift to super, locks, sides), not only the three
            // the report encodes: dropping or passing the others must show up as a difference.
            let mods = Mods::from_bits_truncate(rng.below(1024) as u16);
            let event = MouseEvent {
                kind,
                mods,
                x: places[rng.below(places.len())],
                y: places[rng.below(places.len())],
            };

            // The oracle's caller-side held flag, tracked independently of the engine.
            let bit = match b {
                B::Unknown | B::Ten | B::Eleven => 0,
                other => 1_u16 << (other as u16),
            };
            match kind {
                MouseKind::Press(_) => held |= bit,
                MouseKind::Release(_) => held &= !bit,
                MouseKind::Motion(_) => {}
            }
            oracle.set_any_button_pressed(held != 0);
            let (action, button) = match kind {
                MouseKind::Press(b) => (MouseAction::Press, Some(b)),
                MouseKind::Release(b) => (MouseAction::Release, Some(b)),
                MouseKind::Motion(b) => (MouseAction::Motion, b),
            };
            oracle.set_action(action);
            oracle.set_button(button.map(|b| VtButton::Raw(oracle_button(b))));
            oracle.set_mods(event.mods.bits());
            oracle.set_position(event.x, event.y);
            let mut buf = [0_u8; 1024];
            let written = oracle.encode_into(&mut buf).expect("oracle encode");

            let ours = encode_mouse(&event, modes, geo, &mut state);
            // The one reviewed difference: libghostty writes a UTF-8 coordinate above 2014 as a
            // three- or four-byte scalar; the engine clamps to 2014 (xterm's limit), so every
            // scalar stays within two bytes. Both must still report, the engine's no longer.
            if format == F::Utf8 && buf[..written].iter().any(|b| *b >= 0xE0) {
                assert!(
                    !ours.is_empty() && ours.as_slice().iter().all(|b| *b < 0xE0),
                    "UTF-8 clamp: {geometry:?} sequence {sequence} step {step}: {event:?}"
                );
                assert!(ours.len() <= written);
                clamped += 1;
                continue;
            }
            compared += 1;
            assert_eq!(
                ours.as_slice(),
                &buf[..written],
                "{tracking:?} {format:?} {geometry:?} sequence {sequence} step {step}: {event:?}"
            );
        }
    }
    (compared, clamped)
}

#[test]
fn mouse_encoding_equals_libghostty() {
    let sequences: usize = std::env::var("CONFORMANCE_MOUSE_SEQUENCES")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(300);
    let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
    let (mut compared, mut clamped) = (0, 0);
    for tracking in TRACKINGS {
        for format in FORMATS {
            for geometry in GEOMETRIES {
                let (c, k) = run_sequences(tracking, format, geometry, sequences, &mut rng);
                compared += c;
                clamped += k;
            }
        }
    }
    println!("{compared} events compared byte for byte, {clamped} at the UTF-8 clamp");
    assert!(clamped > 0, "the clamp case must be reached");
}

/// Alternate scroll has no libghostty encoder of its own; `Terminal::alternate_scroll_keys`
/// reads the terminal's real modes (screen, tracking, DECSET 1007, DECCKM) and builds the keys,
/// so it is the oracle for the engine's mode decision and key choice.
#[test]
fn alternate_scroll_equals_the_terminal_helper() {
    let sets = [
        ("\x1b[?1049h", "\x1b[?1049l"),
        ("\x1b[?1000h", "\x1b[?1000l"),
        ("\x1b[?1007h", "\x1b[?1007l"),
        ("\x1b[?1h", "\x1b[?1l"),
    ];
    for mask in 0..16_u32 {
        let mut terminal = Terminal::without_scrollback(24, 80).expect("terminal");
        for (bit, (on, off)) in sets.iter().enumerate() {
            terminal.feed(if mask >> bit & 1 == 1 { on } else { off }.as_bytes());
        }
        let modes = AltScrollModes {
            alternate_screen: mask & 1 != 0,
            mouse_tracking: mask & 2 != 0,
            alternate_scroll: mask & 4 != 0,
            cursor_keys_application: mask & 8 != 0,
        };
        for lines in (-64_i32..=64).chain([-1, 1]) {
            let ours = alternate_scroll(lines, modes);
            let theirs = terminal.alternate_scroll_keys(lines as isize);
            assert_eq!(
                ours.as_ref().map(|o| o.as_slice()),
                theirs.as_deref(),
                "mask {mask:#06b} lines {lines}"
            );
        }
    }
}

/// Past 65535 cells (or 2^31 pixels) libghostty's float-to-int conversion is undefined, so
/// there is nothing to compare: this prints what the oracle does and pins the engine's
/// defined behaviour (last cell, saturated pixel).
#[test]
fn huge_positions_are_clamped_by_the_engine() {
    let geo = MouseGeometry::new(640, 384, 8, 16).expect("geometry");
    for (format, tail) in [(F::Sgr, "m"), (F::SgrPixels, "m")] {
        let modes = MouseModes {
            tracking: T::Normal,
            format,
        };
        let mut terminal = Terminal::without_scrollback(24, 80).expect("terminal");
        terminal.feed(&decset(T::Normal, format));
        for v in [
            1.0e6_f32,
            3.0e9,
            5.0e9,
            1.0e20,
            f32::MAX,
            f32::INFINITY,
            f32::NEG_INFINITY,
        ] {
            let mut oracle = MouseEncoder::new().expect("mouse encoder");
            oracle.sync_from_terminal(&terminal);
            oracle.set_size(640, 384, 8, 16);
            oracle.set_action(MouseAction::Release);
            oracle.set_button(Some(VtButton::Raw(ffi::GHOSTTY_MOUSE_BUTTON_LEFT)));
            oracle.set_position(v, v);
            let mut buf = [0_u8; 64];
            let written = oracle.encode_into(&mut buf).expect("oracle encode");
            let event = MouseEvent {
                kind: MouseKind::Release(B::Left),
                mods: Mods::default(),
                x: v,
                y: v,
            };
            let ours = encode_mouse(&event, modes, geo, &mut MouseState::default());
            println!(
                "{format:?} {v:e}: oracle {:?} engine {:?}",
                String::from_utf8_lossy(&buf[..written]),
                String::from_utf8_lossy(ours.as_slice())
            );
            let pixel = |n: i64| format!("\x1b[<0;{n};{n}{tail}");
            let expected = match format {
                F::SgrPixels if v == 1.0e6 => pixel(1_000_000),
                F::SgrPixels if v > 0.0 => pixel(i64::from(i32::MAX)),
                F::SgrPixels => pixel(i64::from(i32::MIN)),
                _ if v > 0.0 => format!("\x1b[<0;80;24{tail}"),
                _ => format!("\x1b[<0;1;1{tail}"),
            };
            assert_eq!(ours.as_slice(), expected.as_bytes(), "{format:?} {v:e}");
        }
    }
}
