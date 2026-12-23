//! Format constants and the per-line flag word.

use crate::storage::cell::Semantic;
use crate::storage::style::Style;

/// Version byte at the start of every payload.
pub const FORMAT_VERSION: u8 = 1;
/// Largest payload a block may declare; the decoder refuses more before allocating.
pub const MAX_BLOCK_PAYLOAD_BYTES: usize = 1_310_720;
/// Closed payload size at which the open tail seals.
pub const SEAL_PAYLOAD_BYTES: usize = 64 * 1024;
/// Most lines in one block.
pub const MAX_BLOCK_LINES: usize = 4096;
/// Largest text and run payload of one piece of a long line.
pub const PIECE_PAYLOAD_BYTES: usize = 1 << 20;
/// Largest line text in one stored line.
pub const MAX_LINE_BYTES: usize = 1 << 20;
/// Resident bytes charged per line (`cells: u32`, `flags: u16`).
pub const RESIDENT_BYTES_PER_LINE: u64 = 6;
/// Fixed resident bytes charged per block.
pub const BLOCK_OVERHEAD_BYTES: u64 = 256;
/// Payload slack kept free when cutting a piece: one maximal cluster, its run and a link entry.
pub const PIECE_SLACK_BYTES: usize = 2_400;
/// Sealed payloads up to this size are compressed at seal.
pub const INLINE_COMPRESS_BYTES: usize = 256 * 1024;

/// Per-line flags; see the flag constants. Unknown bits are corrupt, not ignored.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Default, Debug)]
pub struct LineFlags(u16);

impl LineFlags {
    /// Every scalar is ASCII.
    pub const ASCII: LineFlags = LineFlags(0x0001);
    /// Every cluster is one narrow scalar of width 1 that nothing can join: no wide cell, no mark,
    /// joiner or cluster, so the rows at any width are `ceil(cells / width)`.
    pub const SIMPLE_WIDTH: LineFlags = LineFlags(0x0002);
    /// At least one run carries a link.
    pub const HAS_LINK: LineFlags = LineFlags(0x0004);
    /// The first row was a Kitty Unicode placeholder row.
    pub const KITTY_PLACEHOLDER: LineFlags = LineFlags(0x0020);
    /// Printed in legacy width mode.
    pub const LEGACY_WIDTH: LineFlags = LineFlags(0x0040);
    /// The line must not be reflowed.
    pub const NO_REFLOW: LineFlags = LineFlags(0x0080);
    /// A piece cut by the size limit: the next stored line continues it.
    pub const CONTINUES: LineFlags = LineFlags(0x0100);
    /// Reserved for history eviction; never interpreted by this crate's decoder.
    pub const EVICTED: LineFlags = LineFlags(0x0200);
    /// Reserved for regions; never interpreted by this crate's decoder.
    pub const HIDDEN: LineFlags = LineFlags(0x0400);

    const PROMPT_MASK: u16 = 0x0018;
    const PROMPT_SHIFT: u32 = 3;
    const KNOWN: u16 = 0x0001
        | 0x0002
        | 0x0004
        | Self::PROMPT_MASK
        | 0x0020
        | 0x0040
        | 0x0080
        | 0x0100
        | 0x0200
        | 0x0400;

    /// No flag set.
    pub const fn empty() -> LineFlags {
        LineFlags(0)
    }

    /// The raw word.
    pub const fn bits(self) -> u16 {
        self.0
    }

    /// `Some` unless a reserved bit or the reserved prompt value 3 is set.
    pub fn from_bits(bits: u16) -> Option<LineFlags> {
        let prompt = (bits & Self::PROMPT_MASK).wrapping_shr(Self::PROMPT_SHIFT);
        (bits & !Self::KNOWN == 0 && prompt <= 2).then_some(LineFlags(bits))
    }

    /// Whether every bit of `flag` is set.
    pub const fn has(self, flag: LineFlags) -> bool {
        self.0 & flag.0 == flag.0
    }

    /// The flags with `flag` added.
    #[must_use]
    pub const fn with(self, flag: LineFlags) -> LineFlags {
        LineFlags(self.0 | flag.0)
    }

    /// The flags with `flag` removed.
    #[must_use]
    pub const fn without(self, flag: LineFlags) -> LineFlags {
        LineFlags(self.0 & !flag.0)
    }

    /// OSC 133 mark of the first row: 0 none, 1 prompt, 2 continuation.
    pub const fn prompt(self) -> u8 {
        (self.0 & Self::PROMPT_MASK).wrapping_shr(Self::PROMPT_SHIFT) as u8
    }

    /// The flags with the prompt mark replaced (values above 2 become 0).
    #[must_use]
    pub const fn with_prompt(self, prompt: u8) -> LineFlags {
        let p = if prompt <= 2 { prompt as u16 } else { 0 };
        LineFlags((self.0 & !Self::PROMPT_MASK) | p.wrapping_shl(Self::PROMPT_SHIFT))
    }
}

/// A hyperlink stored in a block's link table.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct LinkOwned {
    /// The program-chosen id, if any.
    pub id: Option<String>,
    /// The target.
    pub uri: String,
}

/// One palette entry: a style without its link, the block-local link index (1-based, 0 none)
/// and the OSC 133 mark. Index 0 of the palette is the implicit default and has no entry.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct PaletteEntry {
    /// Colours and attributes; `style.link` is always `LinkId::NONE` here.
    pub style: Style,
    /// Block-local link, 1-based; 0 for none.
    pub link: u32,
    /// OSC 133 mark.
    pub semantic: Semantic,
}
