//! Typed Kitty graphics replies: ids, a closed message table and the wire writer.
//!
//! A reply carries integers and a message chosen from a closed table, so no byte of a
//! request is ever echoed.

use std::num::NonZeroU32;

use crate::graphics::command::Quiet;

/// Longest reply the engine writes; a suspended request's reply slot reserves this much.
pub const KITTY_REPLY_MAX: usize = 128;

/// Longest message text, in bytes.
pub const MESSAGE_MAX: usize = 64;

/// What was not found (`ENOENT`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(missing_docs)] // the variant names are the message texts
pub enum NoEntWhat {
    Image,
    ParentAncestor,
    SourceFrame,
    DestinationFrame,
}

/// What was invalid (`EINVAL`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(missing_docs)] // the variant names are the message texts
pub enum InvalWhat {
    IdAndNumber,
    IdRequired,
    IdOrNumberRequired,
    VirtualParent,
    SelfParent,
    ImageIncomplete,
    FrameIncomplete,
    FrameDimensions,
    BaseFrame,
    DestinationRect,
    SourceRect,
    RectOverlap,
    RectTooLarge,
    InvalidData,
    Decompression,
    PathTooLong,
    TempNotInTempDir,
    TempNotNamed,
    UnsupportedFormat,
    UnsupportedMedium,
    UnsupportedDepth,
    UnsupportedCompression,
    DimensionsRequired,
    DimensionsTooLarge,
    ControlTooLong,
}

/// What ran out (`ENOSPC`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(missing_docs)] // the variant names are the message texts
pub enum NoSpaceWhat {
    Memory,
    Frames,
    ImageIds,
    Placements,
}

/// Which parent is missing (`ENOPARENT`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(missing_docs)] // the variant names are the message texts
pub enum ParentWhat {
    Image,
    Placement,
}

/// The closed table of reply messages. Each variant has one ASCII text of at most
/// [`MESSAGE_MAX`] bytes; the Ghostty texts are kept verbatim.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(missing_docs)] // the variant names are the message texts
pub enum KittyMessage {
    Ok,
    NoEnt(NoEntWhat),
    Inval(InvalWhat),
    BadFile,
    NoSpace(NoSpaceWhat),
    TooBig,
    NoParent(ParentWhat),
    Cycle,
    TooDeep,
    Busy,
    Cancelled,
    NoMem,
    NoData,
}

impl KittyMessage {
    /// Every message, once.
    pub const ALL: &'static [KittyMessage] = &[
        KittyMessage::Ok,
        KittyMessage::NoEnt(NoEntWhat::Image),
        KittyMessage::NoEnt(NoEntWhat::ParentAncestor),
        KittyMessage::NoEnt(NoEntWhat::SourceFrame),
        KittyMessage::NoEnt(NoEntWhat::DestinationFrame),
        KittyMessage::Inval(InvalWhat::IdAndNumber),
        KittyMessage::Inval(InvalWhat::IdRequired),
        KittyMessage::Inval(InvalWhat::IdOrNumberRequired),
        KittyMessage::Inval(InvalWhat::VirtualParent),
        KittyMessage::Inval(InvalWhat::SelfParent),
        KittyMessage::Inval(InvalWhat::ImageIncomplete),
        KittyMessage::Inval(InvalWhat::FrameIncomplete),
        KittyMessage::Inval(InvalWhat::FrameDimensions),
        KittyMessage::Inval(InvalWhat::BaseFrame),
        KittyMessage::Inval(InvalWhat::DestinationRect),
        KittyMessage::Inval(InvalWhat::SourceRect),
        KittyMessage::Inval(InvalWhat::RectOverlap),
        KittyMessage::Inval(InvalWhat::RectTooLarge),
        KittyMessage::Inval(InvalWhat::InvalidData),
        KittyMessage::Inval(InvalWhat::Decompression),
        KittyMessage::Inval(InvalWhat::PathTooLong),
        KittyMessage::Inval(InvalWhat::TempNotInTempDir),
        KittyMessage::Inval(InvalWhat::TempNotNamed),
        KittyMessage::Inval(InvalWhat::UnsupportedFormat),
        KittyMessage::Inval(InvalWhat::UnsupportedMedium),
        KittyMessage::Inval(InvalWhat::UnsupportedDepth),
        KittyMessage::Inval(InvalWhat::UnsupportedCompression),
        KittyMessage::Inval(InvalWhat::DimensionsRequired),
        KittyMessage::Inval(InvalWhat::DimensionsTooLarge),
        KittyMessage::Inval(InvalWhat::ControlTooLong),
        KittyMessage::BadFile,
        KittyMessage::NoSpace(NoSpaceWhat::Memory),
        KittyMessage::NoSpace(NoSpaceWhat::Frames),
        KittyMessage::NoSpace(NoSpaceWhat::ImageIds),
        KittyMessage::NoSpace(NoSpaceWhat::Placements),
        KittyMessage::TooBig,
        KittyMessage::NoParent(ParentWhat::Image),
        KittyMessage::NoParent(ParentWhat::Placement),
        KittyMessage::Cycle,
        KittyMessage::TooDeep,
        KittyMessage::Busy,
        KittyMessage::Cancelled,
        KittyMessage::NoMem,
        KittyMessage::NoData,
    ];

    /// The text sent after the `;`.
    pub const fn text(self) -> &'static str {
        match self {
            KittyMessage::Ok => "OK",
            KittyMessage::NoEnt(NoEntWhat::Image) => "ENOENT: image not found",
            KittyMessage::NoEnt(NoEntWhat::ParentAncestor) => {
                "ENOENT: parent chain ancestor not found"
            }
            KittyMessage::NoEnt(NoEntWhat::SourceFrame) => "ENOENT: source frame not found",
            KittyMessage::NoEnt(NoEntWhat::DestinationFrame) => {
                "ENOENT: destination frame not found"
            }
            KittyMessage::Inval(what) => match what {
                InvalWhat::IdAndNumber => "EINVAL: image ID and number are mutually exclusive",
                InvalWhat::IdRequired => "EINVAL: image ID required",
                InvalWhat::IdOrNumberRequired => "EINVAL: image ID or number required",
                InvalWhat::VirtualParent => "EINVAL: virtual placement cannot refer to a parent",
                InvalWhat::SelfParent => "EINVAL: placement cannot be its own parent",
                InvalWhat::ImageIncomplete => "EINVAL: image data incomplete",
                InvalWhat::FrameIncomplete => "EINVAL: frame data incomplete",
                InvalWhat::FrameDimensions => "EINVAL: frame dimensions exceed image",
                InvalWhat::BaseFrame => "EINVAL: base frame not found",
                InvalWhat::DestinationRect => "EINVAL: destination rectangle out of bounds",
                InvalWhat::SourceRect => "EINVAL: source rectangle out of bounds",
                InvalWhat::RectOverlap => "EINVAL: source and destination rectangles overlap",
                InvalWhat::RectTooLarge => "EINVAL: rectangle too large",
                InvalWhat::InvalidData => "EINVAL: invalid data",
                InvalWhat::Decompression => "EINVAL: decompression failed",
                InvalWhat::PathTooLong => "EINVAL: file path too long",
                InvalWhat::TempNotInTempDir => "EINVAL: temporary file not in temp dir",
                InvalWhat::TempNotNamed => "EINVAL: temporary file not named correctly",
                InvalWhat::UnsupportedFormat => "EINVAL: unsupported format",
                InvalWhat::UnsupportedMedium => "EINVAL: unsupported medium",
                InvalWhat::UnsupportedDepth => "EINVAL: unsupported pixel depth",
                InvalWhat::UnsupportedCompression => "EINVAL: unsupported compression",
                InvalWhat::DimensionsRequired => "EINVAL: dimensions required",
                InvalWhat::DimensionsTooLarge => "EINVAL: dimensions too large",
                InvalWhat::ControlTooLong => "EINVAL: control data too long",
            },
            KittyMessage::BadFile => "EBADF:file could not be read",
            KittyMessage::NoSpace(NoSpaceWhat::Memory) => "ENOSPC: graphics memory full",
            KittyMessage::NoSpace(NoSpaceWhat::Frames) => "ENOSPC: animation frame storage full",
            KittyMessage::NoSpace(NoSpaceWhat::ImageIds) => "ENOSPC: no free image id",
            KittyMessage::NoSpace(NoSpaceWhat::Placements) => "ENOSPC: placement limit reached",
            KittyMessage::TooBig => "EFBIG: image data too large",
            KittyMessage::NoParent(ParentWhat::Image) => "ENOPARENT: parent image not found",
            KittyMessage::NoParent(ParentWhat::Placement) => {
                "ENOPARENT: parent placement not found"
            }
            KittyMessage::Cycle => "ECYCLE: parent chain creates a cycle",
            KittyMessage::TooDeep => "ETOODEEP: parent chain too deep",
            KittyMessage::Busy => "EBUSY:graphics work limit",
            KittyMessage::Cancelled => "ECANCELED:read cancelled, retry",
            KittyMessage::NoMem => "ENOMEM: out of memory",
            KittyMessage::NoData => "ENODATA: insufficient data",
        }
    }

    /// Whether this is the success message.
    pub const fn is_ok(self) -> bool {
        matches!(self, KittyMessage::Ok)
    }
}

// i < ALL.len() in the loop condition, so the index is in range.
#[allow(clippy::indexing_slicing, clippy::arithmetic_side_effects)]
const fn longest_text() -> usize {
    let mut i = 0;
    let mut longest = 0;
    while i < KittyMessage::ALL.len() {
        let n = KittyMessage::ALL[i].text().len();
        if n > longest {
            longest = n;
        }
        i += 1;
    }
    longest
}

const _: () = assert!(longest_text() <= MESSAGE_MAX);

/// One reply to a graphics command. Written only when an id or an image number is present.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KittyResponse {
    /// `i=`.
    pub id: Option<NonZeroU32>,
    /// `I=`.
    pub number: Option<NonZeroU32>,
    /// `p=`.
    pub placement: Option<NonZeroU32>,
    /// `r=`: the animation frame number assigned or edited.
    pub frame: Option<NonZeroU32>,
    /// The closed-table message.
    pub message: KittyMessage,
}

impl KittyResponse {
    /// Builds a reply from raw ids, where 0 means absent.
    pub fn new(
        id: u32,
        number: u32,
        placement: u32,
        frame: u32,
        message: KittyMessage,
    ) -> KittyResponse {
        KittyResponse {
            id: NonZeroU32::new(id),
            number: NonZeroU32::new(number),
            placement: NonZeroU32::new(placement),
            frame: NonZeroU32::new(frame),
            message,
        }
    }

    /// Whether a command with this `q=` level gets this reply (`Failures` hides everything).
    pub fn visible(&self, quiet: Quiet) -> bool {
        match quiet {
            Quiet::No => true,
            Quiet::Ok => !self.message.is_ok(),
            Quiet::Failures => false,
        }
    }

    /// Appends `ESC _ G i=..,I=..,p=..,r=.. ; text ESC \` to `out`. Returns false and writes
    /// nothing when neither an id nor a number is set.
    pub fn encode(&self, out: &mut Vec<u8>) -> bool {
        if self.id.is_none() && self.number.is_none() {
            return false;
        }
        out.extend_from_slice(b"\x1b_G");
        let mut first = true;
        let fields = [
            (b'i', self.id),
            (b'I', self.number),
            (b'p', self.placement),
            (b'r', self.frame),
        ];
        for (key, value) in fields {
            if let Some(value) = value {
                if !first {
                    out.push(b',');
                }
                first = false;
                out.push(key);
                out.push(b'=');
                push_decimal(out, value.get());
            }
        }
        out.push(b';');
        out.extend_from_slice(self.message.text().as_bytes());
        out.extend_from_slice(b"\x1b\\");
        true
    }
}

fn push_decimal(out: &mut Vec<u8>, mut n: u32) {
    const DIGITS: &[u8; 10] = b"0123456789";
    let mut digits = [b'0'; 10];
    let mut len = 0_usize;
    loop {
        let digit = DIGITS.get((n % 10) as usize).copied().unwrap_or(b'0');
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
        out.push(*digit);
    }
}
