//! Kani harnesses for `input::mouse`. Compiled only under `cfg(kani)` (included by
//! `input/mouse/mod.rs`); run with `cargo kani -p tililix-engine --harness <name>` once Kani
//! is installed. Floating point is not modelled here (Kani's float rounding is not relied
//! on); the 2^32 sweep in `tests/input_mouse_axis.rs` covers the conversion.

use super::encode::{button_code, write_report};
use super::{
    alternate_scroll, AltScrollModes, GridCell, MouseButton, MouseFormat, MouseKind, MouseModes,
    MouseState, MAX_ALT_SCROLL_KEYS, MOUSE_OUT_MAX,
};
use crate::input::Mods;

/// No button, action, modifier set, tracking mode or format makes a code above 189 (the
/// largest is button Nine, 129, plus shift, alt, ctrl and motion: 129 + 28 + 32): the
/// bound `every_report_fits_the_buffer` and `utf8_reports_have_no_long_scalars` assume.
#[kani::proof]
fn button_code_stays_within_189() {
    let kind: MouseKind = kani::any();
    let mods = Mods::from_bits_truncate(kani::any());
    let modes = MouseModes {
        tracking: kani::any(),
        format: kani::any(),
    };
    if let Some(code) = button_code(kind, mods, modes) {
        assert!(code <= 189);
    }
}

/// For any format, any code a button, modifiers and motion can make, and any cell or pixel,
/// the report fits the buffer, so the fail-closed path never fires: the output is empty
/// exactly when the X10 format cannot hold the cell.
#[kani::proof]
#[kani::unwind(12)]
fn every_report_fits_the_buffer() {
    let format: MouseFormat = kani::any();
    let code: u8 = kani::any();
    kani::assume(code <= 189);
    let cell = GridCell {
        x: kani::any(),
        y: kani::any(),
    };
    let out = write_report(format, code, kani::any(), cell, kani::any(), kani::any());
    assert!(out.len() <= MOUSE_OUT_MAX);
    let x10_cannot = format == MouseFormat::X10 && (cell.x > 222 || cell.y > 222);
    assert_eq!(out.is_empty(), x10_cannot);
    if format == MouseFormat::Utf8 {
        assert!(out.len() <= 9);
    }
}

/// A UTF-8 report holds at most two-byte scalars: no byte of the tail is a three- or
/// four-byte lead (0xE0 and above).
#[kani::proof]
#[kani::unwind(12)]
fn utf8_reports_have_no_long_scalars() {
    let code: u8 = kani::any();
    kani::assume(code <= 189);
    let cell = GridCell {
        x: kani::any(),
        y: kani::any(),
    };
    let out = write_report(MouseFormat::Utf8, code, false, cell, 0, 0);
    assert!(out.as_slice().iter().skip(3).all(|b| *b < 0xE0));
}

/// After any sequence of three presses, releases and forgets of any buttons, only reportable
/// buttons are held: `Unknown`, `Ten` and `Eleven` never are.
#[kani::proof]
#[kani::unwind(5)]
fn the_held_set_only_holds_reportable_buttons() {
    let mut state = MouseState::default();
    let mut step = 0;
    while step < 3 {
        let button: MouseButton = kani::any();
        match kani::any::<u8>() % 3 {
            0 => state.press(button),
            1 => state.release(button),
            _ => state.forget(button),
        }
        step += 1;
    }
    let probe: MouseButton = kani::any();
    if state.is_held(probe) {
        assert!(probe.is_reportable());
    }
}

/// For any line count the alternate-scroll output is at most 64 whole keys.
#[kani::proof]
#[kani::unwind(70)]
fn alternate_scroll_is_bounded() {
    let lines: i32 = kani::any();
    let modes = AltScrollModes {
        alternate_screen: true,
        mouse_tracking: false,
        alternate_scroll: true,
        cursor_keys_application: kani::any(),
    };
    if let Some(out) = alternate_scroll(lines, modes) {
        assert!(out.as_slice().len() <= MAX_ALT_SCROLL_KEYS * 3);
        assert!(out.as_slice().len() % 3 == 0);
    }
}
