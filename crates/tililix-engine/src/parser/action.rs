//! `Action`: what a decoded event asks the terminal to do, as typed data.
//!
//! Counts are `u16` and at least 1 unless a field says otherwise; "1-based" values are never 0. The
//! carriers that hold raw payload bytes (`SgrParams`, `TcapNames`, the colour items) keep their fields
//! `pub(crate)` so the decoder modules that iterate them can reach the bytes.

use super::event::{SepSet, StreamEvent, Terminator};
use super::protocol::{
    CharsetId, CursorShape, EraseDisplay, EraseLine, GSlot, Notification, ProgressState,
    StatusDisplay,
};
use crate::unicode::Text;

/// One decoded event. At most one per event; a list (modes, SGR, colour items) is one action holding it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Action<'a> {
    /// A text run for the printer, with its scanned ASCII prefix.
    Print(Text<'a>),
    /// BEL.
    Bell,
    /// BS.
    Backspace,
    /// LF, VT and FF.
    LineFeed,
    /// CR.
    CarriageReturn,
    /// ENQ: the answerback request.
    Enquiry,
    /// SO: lock G1 into GL.
    ShiftOut,
    /// SI: lock G0 into GL.
    ShiftIn,
    /// HT, CHT, CBT.
    Tab(TabMove),
    /// Cursor movement and the index family.
    Cursor(CursorOp),
    /// ED, EL, ECH and their selective forms.
    Erase(EraseOp),
    /// Insert, delete and repeat.
    Edit(EditOp),
    /// SU and SD.
    Scroll(ScrollOp),
    /// HTS, TBC, CTC, DECST8C.
    TabStop(TabStopOp),
    /// DECSTBM and DECSLRM.
    Margins(MarginOp),
    /// SM, RM, DECSET, DECRST and the save and restore forms.
    Mode(ModeOp<'a>),
    /// Designate, lock or single-shift a character set.
    Charset(CharsetOp),
    /// ESC 7.
    SaveCursor,
    /// ESC 8 and `CSI u`.
    RestoreCursor,
    /// SGR: the raw parameter list, iterated by the printer's pen code.
    Sgr(SgrParams<'a>),
    /// DECSCUSR.
    CursorStyle(CursorStyleOp),
    /// DECKPAM and DECKPNM.
    Keypad {
        /// Application keypad on.
        application: bool,
    },
    /// SPA, EPA and DECSCA.
    Protection(ProtectionOp),
    /// DECSASD.
    StatusDisplay(StatusDisplay),
    /// `CSI > 4 ; n m` and its reset forms: `None` is off, `Some(2)` is numeric.
    ModifyOtherKeys(Option<u8>),
    /// The Kitty keyboard protocol stack operations.
    KittyKeyboard(KittyKeyboardOp),
    /// XTSHIFTESCAPE.
    MouseShiftCapture(bool),
    /// RIS and DECSTR.
    Reset(ResetKind),
    /// DECALN.
    ScreenAlignment,
    /// XTWINOPS operations the engine acts on.
    Window(WindowOp),
    /// A request that gets a typed reply.
    Query(Query<'a>),
    /// OSC 0 and 2, valid UTF-8, cut to 1024 bytes.
    Title(&'a str),
    /// OSC 8; `None` ends the link.
    Hyperlink(Option<Link<'a>>),
    /// OSC 7 and 9;9: raw and untrusted, the host validates.
    Pwd(&'a [u8]),
    /// OSC 9, 777 and the ConEmu forms.
    Notify(Notification<'a>),
    /// OSC 9;4.
    Progress(ProgressState),
    /// OSC 4, 10 to 19, 104, 110 to 119.
    Colour(ColourOp<'a>),
    /// OSC 133.
    Prompt(PromptMark<'a>),
    /// A clipboard or graphics stream event, consumed by the stream handlers.
    Stream(StreamEvent<'a>),
}

/// A tab motion.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TabMove {
    /// HT and CHT: this many tab stops forward.
    Forward(u16),
    /// CBT: this many tab stops back.
    Back(u16),
}

/// A cursor motion.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CursorOp {
    /// CUU.
    Up(u16),
    /// CUD.
    Down(u16),
    /// CUF.
    Forward(u16),
    /// CUB.
    Back(u16),
    /// CNL: down, then column 1.
    NextLine(u16),
    /// CPL: up, then column 1.
    PrevLine(u16),
    /// CHA and HPA: absolute column, 1-based.
    Column(u16),
    /// HPR: columns to the right.
    ColumnRel(u16),
    /// VPA: absolute row, 1-based.
    Row(u16),
    /// VPR: rows down.
    RowRel(u16),
    /// CUP and HVP, 1-based.
    Position {
        /// Row.
        row: u16,
        /// Column.
        col: u16,
    },
    /// IND.
    Index,
    /// NEL.
    NextLineEsc,
    /// RI.
    ReverseIndex,
    /// DECBI.
    BackIndex,
    /// DECFI.
    ForwardIndex,
}

/// An erase.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EraseOp {
    /// ED and DECSED.
    Display {
        /// The region.
        mode: EraseDisplay,
        /// Spare DECSCA-protected cells.
        selective: bool,
    },
    /// EL and DECSEL.
    Line {
        /// The region.
        mode: EraseLine,
        /// Spare DECSCA-protected cells.
        selective: bool,
    },
    /// ECH.
    Chars(u16),
}

/// An insert, delete or repeat.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EditOp {
    /// ICH.
    InsertChars(u16),
    /// DCH.
    DeleteChars(u16),
    /// IL.
    InsertLines(u16),
    /// DL.
    DeleteLines(u16),
    /// DECIC.
    InsertColumns(u16),
    /// DECDC.
    DeleteColumns(u16),
    /// REP: the count is clamped by the printer.
    Repeat(u16),
}

/// A region scroll.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScrollOp {
    /// SU.
    Up(u16),
    /// SD.
    Down(u16),
}

/// A tab-stop edit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TabStopOp {
    /// HTS and CTC 0.
    SetHere,
    /// TBC 0 and CTC 2.
    ClearHere,
    /// TBC 3 and CTC 5.
    ClearAll,
    /// DECST8C.
    ResetDefault,
}

/// A margin change; `None` is the default edge.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MarginOp {
    /// DECSTBM.
    TopBottom {
        /// First row, 1-based.
        top: Option<u16>,
        /// Last row, 1-based.
        bottom: Option<u16>,
    },
    /// DECSLRM (`CSI l ; r s` with one or two parameters).
    LeftRight {
        /// First column, 1-based.
        left: Option<u16>,
        /// Last column, 1-based.
        right: Option<u16>,
    },
    /// A bare `CSI s`: DECSLRM when mode 69 is set, otherwise save cursor.
    LeftRightOrSaveCursor,
}

/// What a mode sequence does with its numbers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ModeVerb {
    /// SM and DECSET.
    Set,
    /// RM and DECRST.
    Reset,
    /// XTSAVE.
    Save,
    /// XTRESTORE.
    Restore,
}

/// A mode list, applied in order; numbers the mode table does not know pass through.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ModeOp<'a> {
    /// The verb.
    pub op: ModeVerb,
    /// ANSI modes (no `?` leader) rather than DEC private modes.
    pub ansi: bool,
    /// At least one mode number.
    pub modes: &'a [u16],
}

/// A character-set operation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CharsetOp {
    /// `ESC ( ) * +` with `B`, `A` or `0`.
    Designate {
        /// The slot.
        slot: GSlot,
        /// The set.
        set: CharsetId,
    },
    /// LS2, LS3, LS1R, LS2R, LS3R.
    Lock {
        /// GL when true, GR when false.
        gl: bool,
        /// The slot invoked.
        slot: GSlot,
    },
    /// SS2 and SS3: the next character only.
    Single(GSlot),
}

/// A reset.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResetKind {
    /// RIS.
    Full,
    /// DECSTR.
    Soft,
}

/// DECSCUSR.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CursorStyleOp {
    /// 0: the configured style.
    Default,
    /// 1 to 6.
    Set {
        /// The shape.
        shape: CursorShape,
        /// Blinking.
        blink: bool,
    },
}

/// A protection change.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProtectionOp {
    /// SPA.
    IsoOn,
    /// EPA.
    IsoOff,
    /// DECSCA 1.
    DecOn,
    /// DECSCA 0 and 2.
    DecOff,
}

/// How a Kitty keyboard `set` combines the flags with the current ones.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FlagSet {
    /// Replace (1).
    Replace,
    /// Set the given bits (2).
    Or,
    /// Clear the given bits (3).
    AndNot,
}

/// A Kitty keyboard stack operation; flags are the low five bits (0 to 31).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KittyKeyboardOp {
    /// `CSI ? u`.
    Query,
    /// `CSI > flags u`.
    Push(u8),
    /// `CSI < n u`.
    Pop(u16),
    /// `CSI = flags ; how u`.
    Set {
        /// The flags.
        flags: u8,
        /// How they combine.
        how: FlagSet,
    },
}

/// An XTWINOPS operation the engine acts on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WindowOp {
    /// `CSI 8 ; rows ; cols t`; 0 means keep the current size.
    ResizeChars {
        /// Rows.
        rows: u16,
        /// Columns.
        cols: u16,
    },
    /// `CSI 22 ; 0 t` and `CSI 22 ; 2 t`.
    TitlePush,
    /// `CSI 23 ; 0 t` and `CSI 23 ; 2 t`.
    TitlePop,
}

/// The SGR parameter list as the parser delivered it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SgrParams<'a> {
    pub(crate) params: &'a [u16],
    pub(crate) colons: SepSet,
}

impl<'a> SgrParams<'a> {
    /// Wraps a parameter list and its colon separators.
    pub const fn new(params: &'a [u16], colons: SepSet) -> SgrParams<'a> {
        SgrParams { params, colons }
    }

    /// The raw parameters; an empty list means reset.
    pub const fn params(&self) -> &'a [u16] {
        self.params
    }

    /// Which gaps between parameters were colons.
    pub const fn colons(&self) -> SepSet {
        self.colons
    }
}

/// A device-attributes request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Da {
    /// `CSI c` and `ESC Z`.
    Primary,
    /// `CSI > c`.
    Secondary,
    /// `CSI = c`.
    Tertiary,
}

/// A device-status request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dsr {
    /// `CSI 5 n`.
    OperatingStatus,
    /// `CSI 6 n`.
    CursorPosition,
    /// `CSI ? 6 n`.
    CursorPositionDec,
    /// `CSI ? 996 n`.
    ColourScheme,
    /// `CSI ? 998 n`.
    Visibility,
}

/// A window-size request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SizeQuery {
    /// `CSI 14 t`.
    TextPixels,
    /// `CSI 16 t`.
    CellPixels,
    /// `CSI 18 t`.
    TextChars,
    /// `CSI 19 t`.
    ScreenChars,
}

/// What a DECRQSS request asks about.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DecrqssKind {
    /// `m`.
    Sgr,
    /// `r`.
    TopBottom,
    /// `s`.
    LeftRight,
    /// ` q`.
    CursorStyle,
    /// Anything else: answered `DCS 0 $ r ST`.
    Other,
}

/// The hex-encoded capability names of an XTGETTCAP request, as sent (`;` separated).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TcapNames<'a> {
    pub(crate) hex: &'a [u8],
}

impl<'a> TcapNames<'a> {
    /// Wraps the DCS payload.
    pub const fn new(hex: &'a [u8]) -> TcapNames<'a> {
        TcapNames { hex }
    }

    /// The payload bytes, undecoded.
    pub const fn raw(&self) -> &'a [u8] {
        self.hex
    }
}

/// A request that gets a typed reply; it carries values, never request bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Query<'a> {
    /// DA1, DA2, DA3.
    DeviceAttributes(Da),
    /// DSR.
    DeviceStatus(Dsr),
    /// DECRQM.
    Mode {
        /// ANSI mode rather than DEC private.
        ansi: bool,
        /// The mode number, unknown ones included.
        number: u16,
    },
    /// XTVERSION.
    XtVersion,
    /// XTWINOPS size reports.
    Size(SizeQuery),
    /// XTGETTCAP.
    XtGetTcap(TcapNames<'a>),
    /// DECRQSS.
    Decrqss(DecrqssKind),
}

/// The slot an OSC 10 to 19 or 110 to 119 addresses (xterm numbering).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DynSlot {
    /// 10: text foreground.
    Foreground,
    /// 11: text background.
    Background,
    /// 12: text cursor.
    Cursor,
    /// 13: pointer foreground.
    PointerForeground,
    /// 14: pointer background.
    PointerBackground,
    /// 15: Tektronix foreground.
    TekForeground,
    /// 16: Tektronix background.
    TekBackground,
    /// 17: highlight background.
    HighlightBackground,
    /// 18: Tektronix cursor.
    TekCursor,
    /// 19: highlight foreground.
    HighlightForeground,
}

impl DynSlot {
    /// The slot of OSC number `10 + n`, for `n` in 0 to 9.
    pub const fn from_offset(n: u8) -> Option<DynSlot> {
        Some(match n {
            0 => DynSlot::Foreground,
            1 => DynSlot::Background,
            2 => DynSlot::Cursor,
            3 => DynSlot::PointerForeground,
            4 => DynSlot::PointerBackground,
            5 => DynSlot::TekForeground,
            6 => DynSlot::TekBackground,
            7 => DynSlot::HighlightBackground,
            8 => DynSlot::TekCursor,
            9 => DynSlot::HighlightForeground,
            _ => return None,
        })
    }

    /// The offset from 10 (0 to 9).
    pub const fn offset(self) -> u8 {
        self as u8
    }
}

/// OSC 4 payload: `index ; spec` pairs, decoded lazily in order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PaletteItems<'a> {
    pub(crate) payload: &'a [u8],
    /// The terminator to echo in a colour reply.
    pub terminator: Terminator,
}

impl<'a> PaletteItems<'a> {
    /// Wraps the OSC payload (the bytes after the first `;`).
    pub const fn new(payload: &'a [u8], terminator: Terminator) -> PaletteItems<'a> {
        PaletteItems {
            payload,
            terminator,
        }
    }

    /// The payload bytes.
    pub const fn payload(&self) -> &'a [u8] {
        self.payload
    }
}

/// OSC 104 payload: the indexes to reset; empty resets the whole palette.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PaletteResetItems<'a> {
    pub(crate) payload: &'a [u8],
}

impl<'a> PaletteResetItems<'a> {
    /// Wraps the OSC payload.
    pub const fn new(payload: &'a [u8]) -> PaletteResetItems<'a> {
        PaletteResetItems { payload }
    }

    /// The payload bytes.
    pub const fn payload(&self) -> &'a [u8] {
        self.payload
    }
}

/// OSC 10 to 19 payload: values for consecutive slots starting at `first`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DynamicItems<'a> {
    pub(crate) first: DynSlot,
    pub(crate) payload: &'a [u8],
    /// The terminator to echo in a colour reply.
    pub terminator: Terminator,
}

impl<'a> DynamicItems<'a> {
    /// Wraps the first slot and the OSC payload.
    pub const fn new(
        first: DynSlot,
        payload: &'a [u8],
        terminator: Terminator,
    ) -> DynamicItems<'a> {
        DynamicItems {
            first,
            payload,
            terminator,
        }
    }

    /// The slot the first value addresses.
    pub const fn first(&self) -> DynSlot {
        self.first
    }

    /// The payload bytes.
    pub const fn payload(&self) -> &'a [u8] {
        self.payload
    }
}

/// A colour operation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ColourOp<'a> {
    /// OSC 4.
    Palette(PaletteItems<'a>),
    /// OSC 104.
    PaletteReset(PaletteResetItems<'a>),
    /// OSC 10 to 19.
    Dynamic(DynamicItems<'a>),
    /// OSC 110 to 119.
    DynamicReset(DynSlot),
}

/// An OSC 8 hyperlink.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Link<'a> {
    /// The `id=` parameter.
    pub id: Option<&'a str>,
    /// The target, at most 8192 bytes.
    pub uri: &'a str,
}

/// What an OSC 133 mark announces. The letters are libghostty's; there is no `M`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PromptKind {
    /// `L`: a fresh line; takes no options.
    FreshLine,
    /// `A` and ConEmu `9;12`: a fresh line, then the prompt starts.
    PromptStart,
    /// `N`: a new command; libghostty does exactly what `A` does.
    NewCommand,
    /// `P`: the prompt text starts, without a fresh line.
    PromptText,
    /// `B`: the prompt ends and input starts, until `C` or another prompt.
    InputStart,
    /// `I`: as `B`, but the input ends at the end of the line.
    InputToEol,
    /// `C`: the input ends and the output starts.
    OutputStart,
    /// `D`: the command ended; carries the exit code when given.
    CommandEnd,
}

/// The `k=` option of an OSC 133 mark.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PromptLine {
    /// `i`.
    Initial,
    /// `r`.
    Right,
    /// `c`.
    Continuation,
    /// `s`.
    Secondary,
}

/// The `redraw=` option of an OSC 133 mark.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Redraw {
    /// `0`.
    False,
    /// `1`.
    True,
    /// `last`.
    Last,
}

/// A semantic prompt mark; unknown option values decode to `None`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PromptMark<'a> {
    /// The mark.
    pub kind: PromptKind,
    /// The `k=` option.
    pub prompt_line: Option<PromptLine>,
    /// The `redraw=` option.
    pub redraw: Option<Redraw>,
    /// The exit code of a `D` mark.
    pub exit_code: Option<i32>,
    /// The `aid=` option.
    pub aid: Option<&'a str>,
    /// Whether the mark belongs to a continuation line.
    pub continuation: bool,
}
