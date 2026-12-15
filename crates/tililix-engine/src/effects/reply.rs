//! The closed set of replies: every field is an integer, an enum, text from the engine's own
//! tables or validated host text, so a reply can never echo a request.

use super::host_text::HostText;
use super::kitty_stubs::{ClipboardLocation, Osc5522Reply};
use super::types::{
    ColourSlot, Da1, DecrqssReply, ModeState, Scheme, SizeReply, TcapValue, Terminator,
};
use crate::graphics::response::KittyResponse;

/// One reply, formatted only by [`write_reply`](super::write_reply).
#[derive(Clone, Debug)]
pub enum Reply<'a> {
    /// `CSI I` / `CSI O` (mode 1004).
    Focus {
        /// Whether focus was gained.
        gained: bool,
    },
    /// OSC 5522 status.
    Clipboard5522(Osc5522Reply),
    /// DA1.
    Da1(Da1),
    /// DA2.
    Da2 {
        /// Firmware version number.
        firmware: u16,
    },
    /// DA3.
    Da3 {
        /// Unit id, printed as 8 hex digits.
        unit_id: u32,
    },
    /// `CSI 5 n` answer.
    OperatingStatusOk,
    /// CPR, 1-based.
    CursorPosition {
        /// Row, 1-based.
        row: u16,
        /// Column, 1-based.
        col: u16,
    },
    /// DECXCPR, 1-based.
    CursorPositionDec {
        /// Row, 1-based.
        row: u16,
        /// Column, 1-based.
        col: u16,
    },
    /// `CSI ? 996 n` and mode 2031.
    ColourScheme(Scheme),
    /// `CSI ? 998 n` and mode 2033: whether the pane may be seen.
    Visibility(bool),
    /// XTVERSION.
    XtVersion(&'a HostText),
    /// DECRPM.
    Decrpm {
        /// ANSI mode (no `?` prefix) rather than DEC private.
        ansi: bool,
        /// Mode number.
        number: u16,
        /// Mode state.
        state: ModeState,
    },
    /// DECRQSS.
    Decrqss(DecrqssReply),
    /// XTGETTCAP hit; the name comes from the engine's capability table.
    TcapFound {
        /// Capability name.
        name: &'static str,
        /// Capability value.
        value: &'a TcapValue,
    },
    /// XTGETTCAP miss.
    TcapMissing,
    /// Window size reports.
    Size(SizeReply),
    /// Colour query answer, ended like the query.
    Colour {
        /// The queried colour.
        slot: ColourSlot,
        /// Red, green, blue.
        rgb: (u8, u8, u8),
        /// The request's terminator kind.
        terminator: Terminator,
    },
    /// `CSI ? flags u`.
    KittyKeyboardFlags(u8),
    /// ENQ answer; may be empty (writes nothing).
    Answerback(&'a HostText),
    /// A Kitty graphics response.
    KittyGraphics(KittyResponse),
    /// An approved clipboard body, base64-encoded by the writer. It answers a request through
    /// `ReplyQueue::resolve`; `push_reply` refuses it.
    ClipboardContents {
        /// Target clipboard.
        location: ClipboardLocation,
        /// The request's terminator kind.
        terminator: Terminator,
        /// Raw (unencoded) bytes.
        bytes: &'a [u8],
    },
}
