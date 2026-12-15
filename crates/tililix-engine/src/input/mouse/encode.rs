//! The mouse report: filters, viewport rule, dedup, button code and the five formats.

use super::geometry::{axis_to_pixel, MouseGeometry};
use super::state::MouseState;
use super::types::{
    GridCell, MouseBytes, MouseEvent, MouseFormat, MouseKind, MouseModes, MouseTracking,
};
use crate::input::Mods;

/// Largest cell coordinate the X10 format can write (xterm: 223 one-based).
const X10_MAX_CELL: u32 = 222;
/// Largest cell coordinate the UTF-8 format writes, so `x + 33 <= 0x7FF` and every
/// coordinate is at most two bytes (xterm: 2015 one-based).
const UTF8_MAX_CELL: u32 = 2014;

/// Encodes one pointer event into at most [`MOUSE_OUT_MAX`](super::MOUSE_OUT_MAX) bytes;
/// empty output means "send nothing".
///
/// Steps, in order: a NaN position drops the event (a `Release` still frees its button);
/// the held set is updated from the event; the tracking mode filters; outside the viewport
/// only releases, and presses and motion in Button or Any mode with a button held, are
/// reported; the position becomes a clamped cell; motion in the same cell as the last
/// reported event is dropped (not in SGR-pixels); the dedup cell is stored before the
/// format is chosen, so a report the format cannot write still updates it. A report that
/// would not fit the buffer is never truncated: the result is empty.
pub fn encode_mouse(
    event: &MouseEvent,
    modes: MouseModes,
    geometry: MouseGeometry,
    state: &mut MouseState,
) -> MouseBytes {
    if event.x.is_nan() || event.y.is_nan() {
        if let MouseKind::Release(button) = event.kind {
            state.release(button);
        }
        return MouseBytes::default();
    }
    match event.kind {
        MouseKind::Press(button) => state.press(button),
        MouseKind::Release(button) => state.release(button),
        MouseKind::Motion(_) => {}
    }
    if !is_reported(modes.tracking, event.kind) {
        return MouseBytes::default();
    }
    let release = matches!(event.kind, MouseKind::Release(_));
    if !release && geometry.is_outside(event.x, event.y) {
        let sends_motion = matches!(modes.tracking, MouseTracking::Button | MouseTracking::Any);
        if !sends_motion || !state.any_held() {
            return MouseBytes::default();
        }
    }
    let cell = geometry.cell_at(event.x, event.y);
    let motion = matches!(event.kind, MouseKind::Motion(_));
    if motion && modes.format != MouseFormat::SgrPixels && state.last_cell() == Some(cell) {
        return MouseBytes::default();
    }
    state.set_last_cell(cell);
    let Some(code) = button_code(event.kind, event.mods, modes) else {
        return MouseBytes::default();
    };
    write_report(
        modes.format,
        code,
        release,
        cell,
        axis_to_pixel(event.x),
        axis_to_pixel(event.y),
    )
}

/// The event-mode filter (spec 2.5 step 1).
fn is_reported(tracking: MouseTracking, kind: MouseKind) -> bool {
    use super::types::MouseButton::{Left, Middle, Right};
    match tracking {
        MouseTracking::None => false,
        MouseTracking::X10 => matches!(kind, MouseKind::Press(Left | Middle | Right)),
        MouseTracking::Normal => !matches!(kind, MouseKind::Motion(_)),
        MouseTracking::Button => kind.button().is_some(),
        MouseTracking::Any => true,
    }
}

/// The wire code before the format adds its offset; `None` for a button with no code.
///
/// A legacy-format release is code 3 whichever button it names, resolved before the button
/// is looked at, exactly as libghostty does.
pub(super) fn button_code(kind: MouseKind, mods: Mods, modes: MouseModes) -> Option<u8> {
    let (button, release, motion) = match kind {
        MouseKind::Press(b) => (Some(b), false, false),
        MouseKind::Release(b) => (Some(b), true, false),
        MouseKind::Motion(b) => (b, false, true),
    };
    let keeps_button = matches!(modes.format, MouseFormat::Sgr | MouseFormat::SgrPixels);
    let base = match button {
        None => 3,
        Some(_) if release && !keeps_button => 3,
        Some(b) => b.base_code()?,
    };
    let mut code = u16::from(base);
    if modes.tracking != MouseTracking::X10 {
        if mods.contains(Mods::SHIFT) {
            code = code.saturating_add(4);
        }
        if mods.contains(Mods::ALT) {
            code = code.saturating_add(8);
        }
        if mods.contains(Mods::CTRL) {
            code = code.saturating_add(16);
        }
    }
    if motion {
        code = code.saturating_add(32);
    }
    u8::try_from(code).ok()
}

/// Writes one report; empty when the X10 format cannot hold the cell or the buffer would
/// overflow (which the longest case, 31 bytes, never does).
pub(super) fn write_report(
    format: MouseFormat,
    code: u8,
    release: bool,
    cell: GridCell,
    pixel_x: i32,
    pixel_y: i32,
) -> MouseBytes {
    let mut sink = Sink {
        out: MouseBytes::default(),
        ok: true,
    };
    let column = u64::from(cell.x).saturating_add(1);
    let row = u64::from(cell.y).saturating_add(1);
    let final_byte = if release { b'm' } else { b'M' };
    match format {
        MouseFormat::X10 => {
            if cell.x > X10_MAX_CELL || cell.y > X10_MAX_CELL {
                return MouseBytes::default();
            }
            sink.bytes(b"\x1b[M");
            sink.byte(code.saturating_add(32));
            sink.byte(legacy_coordinate(cell.x));
            sink.byte(legacy_coordinate(cell.y));
        }
        MouseFormat::Utf8 => {
            sink.bytes(b"\x1b[M");
            sink.scalar(u32::from(code).saturating_add(32));
            sink.scalar(cell.x.min(UTF8_MAX_CELL).saturating_add(33));
            sink.scalar(cell.y.min(UTF8_MAX_CELL).saturating_add(33));
        }
        MouseFormat::Sgr => {
            sink.bytes(b"\x1b[<");
            sink.unsigned(u64::from(code));
            sink.byte(b';');
            sink.unsigned(column);
            sink.byte(b';');
            sink.unsigned(row);
            sink.byte(final_byte);
        }
        MouseFormat::Urxvt => {
            sink.bytes(b"\x1b[");
            sink.unsigned(u64::from(code).saturating_add(32));
            sink.byte(b';');
            sink.unsigned(column);
            sink.byte(b';');
            sink.unsigned(row);
            sink.byte(b'M');
        }
        MouseFormat::SgrPixels => {
            sink.bytes(b"\x1b[<");
            sink.unsigned(u64::from(code));
            sink.byte(b';');
            sink.signed(pixel_x);
            sink.byte(b';');
            sink.signed(pixel_y);
            sink.byte(final_byte);
        }
    }
    sink.finish()
}

/// `32 + c + 1` as one byte; `c` is at most 222, so it never saturates.
fn legacy_coordinate(c: u32) -> u8 {
    u8::try_from(c.saturating_add(33)).unwrap_or(u8::MAX)
}

/// Collects bytes into a `MouseBytes`; one overflow poisons the whole report.
struct Sink {
    out: MouseBytes,
    ok: bool,
}

impl Sink {
    fn byte(&mut self, byte: u8) {
        self.ok &= self.out.push(byte);
    }

    fn bytes(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.byte(b);
        }
    }

    fn unsigned(&mut self, mut n: u64) {
        let mut digits = [0_u8; 20];
        let mut len = 0_usize;
        loop {
            let digit = u8::try_from(n % 10).unwrap_or(0).wrapping_add(b'0');
            if let Some(slot) = digits.get_mut(len) {
                *slot = digit;
            }
            len = len.saturating_add(1);
            n /= 10;
            if n == 0 {
                break;
            }
        }
        for digit in digits.iter().take(len).rev() {
            self.byte(*digit);
        }
    }

    fn signed(&mut self, n: i32) {
        if n < 0 {
            self.byte(b'-');
        }
        self.unsigned(u64::from(n.unsigned_abs()));
    }

    /// One scalar as UTF-8, at most two bytes: the argument is capped at U+07FF, so a
    /// surrogate or a three-byte form cannot be produced whatever the caller passes.
    fn scalar(&mut self, cp: u32) {
        let cp = cp.min(0x7FF);
        if cp < 0x80 {
            self.byte(u8::try_from(cp).unwrap_or(0));
        } else {
            let high = u8::try_from(cp.wrapping_shr(6)).unwrap_or(0);
            let low = u8::try_from(cp & 0x3F).unwrap_or(0);
            self.byte(0xC0 | high);
            self.byte(0x80 | low);
        }
    }

    fn finish(self) -> MouseBytes {
        if self.ok {
            self.out
        } else {
            MouseBytes::default()
        }
    }
}
