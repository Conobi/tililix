//! Mouse event, mode and output types.

use crate::input::Mods;

/// Size of the inline report buffer; the longest report is 31 bytes.
pub const MOUSE_OUT_MAX: usize = 32;

/// A mouse button, numbered like libghostty's `GHOSTTY_MOUSE_BUTTON_*`.
///
/// `Unknown`, `Ten` and `Eleven` produce no press or motion report and never enter the held
/// set (a held button the program never saw would turn later outside-viewport motion into
/// reports).
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
#[cfg_attr(kani, derive(kani::Arbitrary))]
pub enum MouseButton {
    /// A button the toolkit could not name.
    Unknown,
    /// Primary button.
    Left,
    /// Middle button.
    Middle,
    /// Secondary button.
    Right,
    /// Wheel up.
    Four,
    /// Wheel down.
    Five,
    /// Wheel left.
    Six,
    /// Wheel right.
    Seven,
    /// Back.
    Eight,
    /// Forward.
    Nine,
    /// Never reported.
    Ten,
    /// Never reported.
    Eleven,
}

impl MouseButton {
    /// This button's bit in the held set; `None` for the three that are never reported.
    pub(super) const fn held_bit(self) -> Option<u16> {
        match self {
            MouseButton::Left => Some(1),
            MouseButton::Middle => Some(2),
            MouseButton::Right => Some(4),
            MouseButton::Four => Some(8),
            MouseButton::Five => Some(16),
            MouseButton::Six => Some(32),
            MouseButton::Seven => Some(64),
            MouseButton::Eight => Some(128),
            MouseButton::Nine => Some(256),
            MouseButton::Unknown | MouseButton::Ten | MouseButton::Eleven => None,
        }
    }

    /// The wire code of a press of this button, before modifier and motion bits.
    pub(super) const fn base_code(self) -> Option<u8> {
        match self {
            MouseButton::Left => Some(0),
            MouseButton::Middle => Some(1),
            MouseButton::Right => Some(2),
            MouseButton::Four => Some(64),
            MouseButton::Five => Some(65),
            MouseButton::Six => Some(66),
            MouseButton::Seven => Some(67),
            MouseButton::Eight => Some(128),
            MouseButton::Nine => Some(129),
            MouseButton::Unknown | MouseButton::Ten | MouseButton::Eleven => None,
        }
    }

    /// False for `Unknown`, `Ten` and `Eleven`.
    pub const fn is_reportable(self) -> bool {
        self.held_bit().is_some()
    }
}

/// What happened. A press or release always has a button; only motion can have none, so a
/// release with no button cannot be built.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[cfg_attr(kani, derive(kani::Arbitrary))]
pub enum MouseKind {
    /// A button went down.
    Press(MouseButton),
    /// A button went up.
    Release(MouseButton),
    /// The pointer moved; the button is the one the host says is held, if any.
    Motion(Option<MouseButton>),
}

impl MouseKind {
    /// The event's button, if it has one.
    pub const fn button(self) -> Option<MouseButton> {
        match self {
            MouseKind::Press(b) | MouseKind::Release(b) => Some(b),
            MouseKind::Motion(b) => b,
        }
    }
}

/// One pointer event in surface pixels.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct MouseEvent {
    /// What happened.
    pub kind: MouseKind,
    /// Only shift, alt and ctrl are read.
    pub mods: Mods,
    /// Surface pixels from the left edge. NaN drops the event; infinities and huge values clamp.
    pub x: f32,
    /// Surface pixels from the top edge; same rules as `x`.
    pub y: f32,
}

/// Which events the program asked for (DECSET 9, 1000, 1002, 1003).
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
#[cfg_attr(kani, derive(kani::Arbitrary))]
pub enum MouseTracking {
    /// No reports.
    #[default]
    None,
    /// Mode 9: presses of left, middle and right only.
    X10,
    /// Mode 1000: presses and releases.
    Normal,
    /// Mode 1002: plus motion while a button is down.
    Button,
    /// Mode 1003: all motion.
    Any,
}

/// How a report is written (DECSET 1005, 1006, 1015, 1016; none is the X10 format).
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
#[cfg_attr(kani, derive(kani::Arbitrary))]
pub enum MouseFormat {
    /// `ESC [ M` and three bytes; columns and rows up to 223.
    #[default]
    X10,
    /// Mode 1005: as X10 with UTF-8 scalars; cells clamp at 2014.
    Utf8,
    /// Mode 1006: `ESC [ < b ; x ; y M` or `m`.
    Sgr,
    /// Mode 1015: `ESC [ b ; x ; y M`.
    Urxvt,
    /// Mode 1016: SGR with surface pixels.
    SgrPixels,
}

/// The two mode choices the encoder reads, copied out of the terminal under its lock.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct MouseModes {
    /// Which events are reported.
    pub tracking: MouseTracking,
    /// How they are written.
    pub format: MouseFormat,
}

/// A zero-based grid cell; `u32` so a huge `screen / cell` never truncates.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct GridCell {
    /// Column.
    pub x: u32,
    /// Row.
    pub y: u32,
}

/// An encoded report: at most [`MOUSE_OUT_MAX`] bytes, empty meaning "send nothing".
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct MouseBytes {
    buf: [u8; MOUSE_OUT_MAX],
    len: u8,
}

impl MouseBytes {
    /// The report; empty when nothing is to be sent.
    pub fn as_slice(&self) -> &[u8] {
        self.buf.get(..usize::from(self.len)).unwrap_or(&[])
    }

    /// Number of bytes in the report.
    pub fn len(&self) -> usize {
        usize::from(self.len)
    }

    /// True when nothing is to be sent.
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Appends one byte; false (and no change) when the buffer is full.
    pub(super) fn push(&mut self, byte: u8) -> bool {
        match self.buf.get_mut(usize::from(self.len)) {
            Some(slot) => {
                *slot = byte;
                self.len = self.len.wrapping_add(1);
                true
            }
            None => false,
        }
    }
}
