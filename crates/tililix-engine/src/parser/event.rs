//! Parser output: the events, the sink that receives them and the answer it gives.

use crate::unicode::Text;

/// What the sink asks `feed` to do after an event.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Flow {
    /// Keep going.
    Continue,
    /// Return from `feed` once the byte that completed this event is handled.
    Stop,
    /// From a stream `Begin` or `Data` only: skip the rest of the stream. Anywhere else it is `Continue`.
    AbortStream,
}

/// Receives events in input order, each at the byte that completes it.
///
/// Events borrow the parser's buffers and the input, so they cannot outlive the call.
pub trait Sink {
    /// Handles one event.
    fn event(&mut self, event: Event<'_>) -> Flow;
}

/// The private-marker byte that opens a CSI parameter list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Leader {
    /// `<`
    Lt,
    /// `=`
    Eq,
    /// `>`
    Gt,
    /// `?`
    Question,
}

impl Leader {
    /// The leader for a byte in `0x3C..=0x3F`.
    pub(crate) const fn from_byte(b: u8) -> Option<Leader> {
        match b {
            b'<' => Some(Leader::Lt),
            b'=' => Some(Leader::Eq),
            b'>' => Some(Leader::Gt),
            b'?' => Some(Leader::Question),
            _ => None,
        }
    }

    /// The byte this leader was parsed from.
    pub const fn byte(self) -> u8 {
        match self {
            Leader::Lt => b'<',
            Leader::Eq => b'=',
            Leader::Gt => b'>',
            Leader::Question => b'?',
        }
    }
}

/// Which gaps between CSI parameters were colons: bit `i` is the separator after parameter `i`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SepSet(pub u32);

impl SepSet {
    /// Whether the separator after parameter `gap` was a colon; out-of-range gaps are `false`.
    pub fn is_colon(self, gap: usize) -> bool {
        u32::try_from(gap)
            .ok()
            .and_then(|g| self.0.checked_shr(g))
            .is_some_and(|rest| rest & 1 == 1)
    }
}

/// How a string ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Terminator {
    /// BEL, OSC only.
    Bel,
    /// A real `ESC \`.
    St,
}

impl Terminator {
    /// The bytes a reply echoes for this terminator: `BEL` or `ESC \`.
    pub const fn bytes(self) -> &'static [u8] {
        match self {
            Terminator::Bel => b"\x07",
            Terminator::St => b"\x1b\\",
        }
    }
}

/// Why a stream stopped before its terminator.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AbortReason {
    /// CAN, SUB, or an `ESC` followed by anything but `\`.
    Cancelled,
    /// The payload passed its latched budget.
    OverBudget,
}

/// The string kinds handed on as streams.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StreamKind {
    /// OSC 52 clipboard.
    Osc52,
    /// OSC 5522 clipboard.
    Osc5522,
    /// OSC 1337 (only `Copy` is used).
    Osc1337,
    /// APC `G`, Kitty graphics.
    ApcKitty,
}

/// One step of a stream: `Begin`, any number of `Data`, then `End` or `Abort`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StreamEvent<'a> {
    /// The kind is known; consumers reset their staging area.
    Begin(StreamKind),
    /// A slice of the input, never empty. Consumers apply nothing before `End`.
    Data(&'a [u8]),
    /// A real terminator was read.
    End(Terminator),
    /// The stream is dead; consumers drop partial state.
    Abort(AbortReason),
}

/// `ESC`, up to two intermediates, a final byte.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Esc<'a> {
    /// Bytes `0x20..=0x2F`, at most two.
    pub intermediates: &'a [u8],
    /// The final byte, `0x30..=0x7E`, never one of the structural `[ ] P _ ^ X`.
    pub final_byte: u8,
}

/// A complete control sequence.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Csi<'a> {
    /// The private marker, if any.
    pub leader: Option<Leader>,
    /// At most 32 saturating `u16` values; an empty parameter is 0.
    pub params: &'a [u16],
    /// Non-zero only for a plain `m`.
    pub colons: SepSet,
    /// Bytes `0x20..=0x2F`, at most two.
    pub intermediates: &'a [u8],
    /// The final byte, `0x40..=0x7E`.
    pub final_byte: u8,
}

/// A complete small OSC string.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Osc<'a> {
    /// Canonical decimal number, 0 to 9999.
    pub number: u16,
    /// Bytes after the first `;`, C0 bytes dropped; empty when there was no `;`.
    pub payload: &'a [u8],
    /// BEL or `ESC \`.
    pub terminator: Terminator,
}

/// A complete small DCS string.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Dcs<'a> {
    /// Header parameters, at most 32.
    pub params: &'a [u16],
    /// Header intermediates, at most two.
    pub intermediates: &'a [u8],
    /// The header's final byte.
    pub final_byte: u8,
    /// The passthrough bytes, DEL dropped, BEL kept.
    pub payload: &'a [u8],
}

/// One parser event.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event<'a> {
    /// A text run: never empty, no C0, DEL or U+0080-U+009F scalar.
    Text(Text<'a>),
    /// A C0 byte other than ESC, CAN and SUB.
    Control(u8),
    /// An escape sequence.
    Esc(Esc<'a>),
    /// A control sequence.
    Csi(Csi<'a>),
    /// A small OSC string.
    Osc(Osc<'a>),
    /// A small DCS string.
    Dcs(Dcs<'a>),
    /// A streamed string.
    Stream(StreamEvent<'a>),
}
