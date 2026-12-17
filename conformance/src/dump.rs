//! The engine-neutral state a subject reports; built from each subject's own safe API and
//! compared field by field.

use crate::types::{NormEvent, Size};

/// How many columns a cell covers.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Width {
    #[default]
    Narrow,
    Wide,
    SpacerTail,
    SpacerHead,
}

/// A resolved colour: the pane default, or an explicit sRGB value.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Colour {
    #[default]
    Default,
    Rgb(u8, u8, u8),
}

/// Bits of [`CellDump::attrs`].
pub mod attr {
    pub const BOLD: u8 = 1;
    pub const ITALIC: u8 = 2;
    pub const STRIKE: u8 = 4;
    pub const INVERSE: u8 = 8;
    pub const DIM: u8 = 16;
    pub const INVISIBLE: u8 = 32;
}

/// One cell: its grapheme, width kind, resolved colours, attributes and hyperlink.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CellDump {
    pub text: String,
    pub width: Width,
    pub fg: Colour,
    pub bg: Colour,
    pub underline_colour: Colour,
    /// 0 none, 1 single, 2 double, 3 curly, 4 dotted, 5 dashed.
    pub underline: u8,
    /// Bits of [`attr`].
    pub attrs: u8,
    pub link: Option<Vec<u8>>,
}

/// One screen row: plain text without trailing blanks, the soft-wrap flag, and (L1) its cells.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RowDump {
    pub text: String,
    pub wrapped: bool,
    pub cells: Vec<CellDump>,
}

/// The cursor; `row` and `col` are `None` when it is outside the viewport.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CursorDump {
    pub row: Option<u16>,
    pub col: Option<u16>,
    pub pending_wrap: bool,
    pub shape: String,
    pub visible: bool,
    pub blinking: bool,
}

/// The colours a query would report now.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ColourDump {
    pub fg: Option<(u8, u8, u8)>,
    pub bg: Option<(u8, u8, u8)>,
    pub cursor: Option<(u8, u8, u8)>,
    pub palette: Option<Vec<(u8, u8, u8)>>,
}

/// Mode state the renderer and the pointer code read (L1).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ModesDump {
    pub reverse_video: bool,
    pub mouse_tracking: bool,
    pub alt_screen: bool,
}

/// One DECRQM answer: `state` is the `Ps` of `CSI ? n ; Ps $ y` (0 unknown, 1 set, 2 reset, 3 and
/// 4 permanent), `None` when no reply came.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ModeProbe {
    pub number: u16,
    pub ansi: bool,
    pub state: Option<u8>,
}

/// What the reply path reveals about one screen.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ScreenProbe {
    /// The raw DECRQSS `m` reply.
    pub pen: Option<Vec<u8>>,
    /// 0-based `(row, col)` after `DECRC`.
    pub saved_cursor: Option<(u16, u16)>,
    /// Five characters: what `q` prints through the current GL, G0, G1, G2 and G3.
    pub charsets: String,
    pub kitty_flags: Option<u32>,
    /// Cells of the screen (filled for the inactive screen only).
    pub cells: Vec<RowDump>,
}

/// Everything L2 reads through replies, on a replayed disposable instance.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ProbeDump {
    pub modes: Vec<ModeProbe>,
    /// Raw DECRQSS `r` reply (top and bottom margins).
    pub top_bottom: Option<Vec<u8>>,
    /// Raw DECRQSS `s` reply (left and right margins).
    pub left_right: Option<Vec<u8>>,
    /// Raw DECRQSS ` q` reply.
    pub cursor_style: Option<Vec<u8>>,
    /// 0-based tab stop columns, last column excluded.
    pub tabs: Vec<u16>,
    pub active: ScreenProbe,
    pub inactive: ScreenProbe,
}

/// A subject's state at one checkpoint.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct StateDump {
    pub size: Size,
    pub screen: Vec<RowDump>,
    /// Scrollback as logical lines: soft wraps joined, trailing blanks trimmed, trailing blank
    /// lines dropped.
    pub history: Vec<String>,
    /// The scrollback the subject was configured with; 0 when unbounded or unknown.
    pub history_cap: usize,
    pub cursor: CursorDump,
    /// `Primary` or `Alternate`.
    pub screen_key: String,
    pub title: String,
    /// The last OSC 7 payload, raw.
    pub pwd: Option<Vec<u8>>,
    pub colours: ColourDump,
    pub modes: ModesDump,
    pub probes: Option<ProbeDump>,
    /// Reply byte strings since the previous dump, boundaries kept.
    pub replies: Vec<Vec<u8>>,
    /// Normalised effects since the previous dump.
    pub events: Vec<NormEvent>,
    /// The Kitty placements and images, when the subject runs with graphics.
    pub graphics: Option<crate::dump_graphics::GraphicsDump>,
}
