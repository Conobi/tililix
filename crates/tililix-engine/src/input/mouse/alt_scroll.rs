//! Alternate scroll (DECSET 1007): wheel turns as cursor keys on the alternate screen.

/// Most keys one call returns; a program-independent bound on a host-supplied count.
pub const MAX_ALT_SCROLL_KEYS: usize = 64;

/// Longest output: 64 keys of 3 bytes.
const ALT_SCROLL_OUT_MAX: usize = 192;

/// The terminal state alternate scroll reads, copied out under the terminal's lock.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct AltScrollModes {
    /// The alternate screen is active.
    pub alternate_screen: bool,
    /// Any mouse tracking mode (9, 1000, 1002, 1003) is on.
    pub mouse_tracking: bool,
    /// DECSET 1007.
    pub alternate_scroll: bool,
    /// DECCKM: cursor keys use `SS3` instead of `CSI`.
    pub cursor_keys_application: bool,
}

/// The cursor keys for one wheel turn: whole 3-byte keys, at most 192 bytes.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct AltScrollBytes {
    buf: [u8; ALT_SCROLL_OUT_MAX],
    len: usize,
}

impl Default for AltScrollBytes {
    fn default() -> Self {
        Self {
            buf: [0; ALT_SCROLL_OUT_MAX],
            len: 0,
        }
    }
}

impl AltScrollBytes {
    /// The keys; empty for a zero-line turn.
    pub fn as_slice(&self) -> &[u8] {
        self.buf.get(..self.len).unwrap_or(&[])
    }

    fn push_key(&mut self, key: &[u8; 3]) {
        for &byte in key {
            if let Some(slot) = self.buf.get_mut(self.len) {
                *slot = byte;
                self.len = self.len.saturating_add(1);
            }
        }
    }
}

/// The Up (`lines < 0`) or Down keys for a wheel turn of `lines`, one per line, capped at
/// [`MAX_ALT_SCROLL_KEYS`].
///
/// `None` when the wheel should scroll the viewport or be reported to the program instead:
/// off the alternate screen, with mouse tracking on, or without mode 1007. `Some` of an empty
/// buffer for a zero-line turn means "handled, send nothing". DECCKM only picks `CSI` or
/// `SS3`; it never decides whether alternate scroll applies.
pub fn alternate_scroll(lines: i32, modes: AltScrollModes) -> Option<AltScrollBytes> {
    if !(modes.alternate_screen && !modes.mouse_tracking && modes.alternate_scroll) {
        return None;
    }
    let key: &[u8; 3] = match (lines < 0, modes.cursor_keys_application) {
        (true, false) => b"\x1b[A",
        (false, false) => b"\x1b[B",
        (true, true) => b"\x1bOA",
        (false, true) => b"\x1bOB",
    };
    let count = usize::try_from(lines.unsigned_abs())
        .unwrap_or(MAX_ALT_SCROLL_KEYS)
        .min(MAX_ALT_SCROLL_KEYS);
    let mut out = AltScrollBytes::default();
    for _ in 0..count {
        out.push_key(key);
    }
    Some(out)
}
