//! Provisional parser-owned value types: the replies and effects need them before the parser
//! directory exists. Each is replaced by a `pub use` of its real definition at the wave merge.

use std::borrow::Cow;

/// How an OSC, DCS or APC string ended; `St` always means a real `ESC \`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Terminator {
    /// `BEL` (0x07).
    Bel,
    /// `ESC \`.
    St,
}

impl Terminator {
    /// The bytes a reply ends with when it echoes the request's terminator kind.
    pub const fn bytes(self) -> &'static [u8] {
        match self {
            Terminator::Bel => b"\x07",
            Terminator::St => b"\x1b\\",
        }
    }
}

/// The pane's colour scheme as reported by `CSI ? 996 n` and mode 2031.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scheme {
    /// Dark background.
    Dark,
    /// Light background.
    Light,
}

/// A DECRPM answer state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ModeState {
    /// Unknown mode (0).
    NotRecognised,
    /// Set (1).
    Set,
    /// Reset (2).
    Reset,
    /// Permanently set (3).
    PermSet,
    /// Permanently reset (4).
    PermReset,
}

impl ModeState {
    /// The `Ps` value of the DECRPM reply.
    pub const fn code(self) -> u8 {
        match self {
            ModeState::NotRecognised => 0,
            ModeState::Set => 1,
            ModeState::Reset => 2,
            ModeState::PermSet => 3,
            ModeState::PermReset => 4,
        }
    }
}

/// Primary device attributes: a conformance level and a set of feature codes below 64.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Da1 {
    /// First parameter of the reply (62 is VT220 level 2).
    pub level: u16,
    features: u64,
}

impl Da1 {
    /// Builds the attributes; codes of 64 or more are ignored (none is defined above 52).
    pub fn new(level: u16, codes: &[u8]) -> Da1 {
        let mut features = 0_u64;
        for &code in codes {
            if code < 64 {
                features |= 1_u64.wrapping_shl(u32::from(code));
            }
        }
        Da1 { level, features }
    }

    /// Feature codes in ascending order, each once.
    pub fn features(&self) -> impl Iterator<Item = u8> + '_ {
        (0_u8..64).filter(move |code| self.features.wrapping_shr(u32::from(*code)) & 1 == 1)
    }
}

/// What a colour query answers about.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ColourSlot {
    /// OSC 4 palette entry.
    Palette(u8),
    /// OSC 10.
    Foreground,
    /// OSC 11.
    Background,
    /// OSC 12.
    Cursor,
}

/// An XTGETTCAP capability value from the engine's table.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TcapValue {
    /// A boolean capability: the reply carries no `=value`.
    Flag,
    /// A string or numeric capability, hex-encoded by the writer.
    Bytes(Vec<u8>),
}

/// One of the window-size reports.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SizeReply {
    /// Mode 2048 in-band report: `CSI 48 ; rows ; cols ; height_px ; width_px t`.
    InBand {
        /// Rows.
        rows: u16,
        /// Columns.
        cols: u16,
        /// Height in pixels.
        height_px: u64,
        /// Width in pixels.
        width_px: u64,
    },
    /// `CSI 14 t`: `CSI 4 ; height_px ; width_px t`.
    TextPixels {
        /// Height in pixels.
        height_px: u64,
        /// Width in pixels.
        width_px: u64,
    },
    /// `CSI 16 t`: `CSI 6 ; height ; width t`.
    CellPixels {
        /// Height in pixels.
        height_px: u32,
        /// Width in pixels.
        width_px: u32,
    },
    /// `CSI 18 t`: `CSI 8 ; rows ; cols t`.
    TextChars {
        /// Rows.
        rows: u16,
        /// Columns.
        cols: u16,
    },
    /// `CSI 19 t`: `CSI 9 ; rows ; cols t`.
    ScreenChars {
        /// Rows.
        rows: u16,
        /// Columns.
        cols: u16,
    },
}

/// A pen colour as DECRQSS reports it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReportColour {
    /// Palette index.
    Indexed(u8),
    /// Direct colour.
    Rgb(u8, u8, u8),
}

/// The pen as DECRQSS `m` reports it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SgrReport {
    /// SGR 1.
    pub bold: bool,
    /// SGR 2.
    pub faint: bool,
    /// SGR 3.
    pub italic: bool,
    /// 0 none, 1 single, 2 double, 3 curly, 4 dotted, 5 dashed.
    pub underline: u8,
    /// SGR 53.
    pub overline: bool,
    /// SGR 5.
    pub blink: bool,
    /// SGR 7.
    pub inverse: bool,
    /// SGR 8.
    pub invisible: bool,
    /// SGR 9.
    pub strike: bool,
    /// Foreground, if not the default.
    pub fg: Option<ReportColour>,
    /// Background, if not the default.
    pub bg: Option<ReportColour>,
}

/// A DECRQSS answer: typed per kind, never an echo of the request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DecrqssReply {
    /// `DCS 0 $ r ST`: unknown request or state not available.
    Invalid,
    /// `m`.
    Sgr(SgrReport),
    /// `r`, 1-based rows.
    TopBottom {
        /// First row, 1-based.
        top: u16,
        /// Last row, 1-based.
        bottom: u16,
    },
    /// `s`, 1-based columns.
    LeftRight {
        /// First column, 1-based.
        left: u16,
        /// Last column, 1-based.
        right: u16,
    },
    /// ` q`: the DECSCUSR style number.
    CursorStyle(u8),
}

/// OSC 9;4 progress.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProgressState {
    /// Hide the bar.
    Remove,
    /// Percentage, 0..=100.
    Set(u8),
    /// Error state, optional percentage.
    Error(Option<u8>),
    /// Indeterminate.
    Indeterminate,
    /// Paused, optional percentage.
    Paused(Option<u8>),
}

/// OSC 9 / 777 notification text; the host sanitises it before display.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Notification<'a> {
    /// Title, possibly empty.
    pub title: Cow<'a, str>,
    /// Body, possibly empty.
    pub body: Cow<'a, str>,
}

impl Notification<'_> {
    /// Title plus body, in bytes.
    pub fn len(&self) -> usize {
        self.title.len().saturating_add(self.body.len())
    }

    /// Whether both parts are empty.
    pub fn is_empty(&self) -> bool {
        self.title.is_empty() && self.body.is_empty()
    }
}
