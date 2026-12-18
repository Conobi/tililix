//! The 8-byte cell and its flag bits.

use crate::storage::style::{Color, StyleId};
use crate::storage::tables::Tables;

const CLUSTER_TAG: u32 = 0x8000_0000;

/// What a cell shows: a Unicode scalar, or an index into the cluster pool. Zero is empty.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Default, Debug)]
pub struct Content(u32);

impl Content {
    /// No content.
    pub const EMPTY: Content = Content(0);

    /// A scalar; NUL is the empty content.
    pub const fn scalar(ch: char) -> Content {
        Content(ch as u32)
    }

    /// A cluster-pool index; `None` when the index needs the tag bit (31 bits only).
    pub const fn cluster(index: u32) -> Option<Content> {
        if index & CLUSTER_TAG != 0 {
            None
        } else {
            Some(Content(index | CLUSTER_TAG))
        }
    }

    /// The raw bits (bit 31 selects a cluster).
    pub const fn bits(self) -> u32 {
        self.0
    }

    /// The scalar, for a non-empty scalar cell.
    pub fn as_scalar(self) -> Option<char> {
        if self.0 & CLUSTER_TAG != 0 || self.0 == 0 {
            None
        } else {
            char::from_u32(self.0)
        }
    }

    /// The cluster-pool index, for a cluster cell.
    pub const fn cluster_index(self) -> Option<u32> {
        if self.0 & CLUSTER_TAG != 0 {
            Some(self.0 & !CLUSTER_TAG)
        } else {
            None
        }
    }
}

/// How a cell sits in a wide pair.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Wide {
    /// One column.
    Narrow,
    /// The left half of a two-column cluster.
    Wide,
    /// The right half; shows nothing.
    SpacerTail,
    /// Last cell of a wrapped row, left blank because a wide cluster did not fit.
    SpacerHead,
}

/// The OSC 133 mark of a cell.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Semantic {
    /// Unmarked.
    None,
    /// Prompt text.
    Prompt,
    /// User input.
    Input,
    /// Command output.
    Output,
}

const WIDE_MASK: u16 = 0b0_0011;
const PROTECTED_BIT: u16 = 0b0_0100;
const SEMANTIC_SHIFT: u32 = 3;
const SEMANTIC_MASK: u16 = 0b1_1000;
const KNOWN_BITS: u16 = 0b1_1111;

/// The cell's flag bits: width (2 bits), DECSCA protection (1), semantic mark (2). The rest stay zero.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Default, Debug)]
pub struct CellFlags(u16);

impl CellFlags {
    /// Narrow, unprotected, unmarked.
    pub const NONE: CellFlags = CellFlags(0);

    /// All three fields at once.
    pub fn new(wide: Wide, semantic: Semantic, protected: bool) -> CellFlags {
        CellFlags::NONE
            .with_wide(wide)
            .with_semantic(semantic)
            .with_protected(protected)
    }

    /// The raw bits.
    pub const fn bits(self) -> u16 {
        self.0
    }

    /// The flags for raw bits, or `None` if a reserved bit is set.
    pub const fn from_bits(bits: u16) -> Option<CellFlags> {
        if bits & !KNOWN_BITS != 0 {
            None
        } else {
            Some(CellFlags(bits))
        }
    }

    /// The pair position.
    pub fn wide(self) -> Wide {
        match self.0 & WIDE_MASK {
            1 => Wide::Wide,
            2 => Wide::SpacerTail,
            3 => Wide::SpacerHead,
            _ => Wide::Narrow,
        }
    }

    /// The OSC 133 mark.
    pub fn semantic(self) -> Semantic {
        match (self.0 & SEMANTIC_MASK).wrapping_shr(SEMANTIC_SHIFT) {
            1 => Semantic::Prompt,
            2 => Semantic::Input,
            3 => Semantic::Output,
            _ => Semantic::None,
        }
    }

    /// Whether DECSCA protects the cell from selective erase.
    pub const fn protected(self) -> bool {
        self.0 & PROTECTED_BIT != 0
    }

    /// The flags with the pair position replaced.
    #[must_use]
    pub fn with_wide(self, wide: Wide) -> CellFlags {
        CellFlags((self.0 & !WIDE_MASK) | wide as u16)
    }

    /// The flags with the semantic mark replaced.
    #[must_use]
    pub fn with_semantic(self, semantic: Semantic) -> CellFlags {
        CellFlags((self.0 & !SEMANTIC_MASK) | (semantic as u16).wrapping_shl(SEMANTIC_SHIFT))
    }

    /// The flags with protection set or cleared.
    #[must_use]
    pub const fn with_protected(self, protected: bool) -> CellFlags {
        CellFlags(if protected {
            self.0 | PROTECTED_BIT
        } else {
            self.0 & !PROTECTED_BIT
        })
    }
}

/// One screen cell. All-zero is the empty cell in the default style.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Default, Debug)]
pub struct Cell {
    content: Content,
    style: StyleId,
    flags: CellFlags,
}

const _: () = assert!(std::mem::size_of::<Cell>() == 8);

impl Cell {
    /// The empty cell in the default style.
    pub const EMPTY: Cell = Cell {
        content: Content::EMPTY,
        style: StyleId::DEFAULT,
        flags: CellFlags::NONE,
    };

    /// A cell from its three parts.
    pub const fn new(content: Content, style: StyleId, flags: CellFlags) -> Cell {
        Cell {
            content,
            style,
            flags,
        }
    }

    /// Whether the cell is empty to clearing, reflow and trimming: narrow, no text and no background. Pen
    /// attributes, a link or a mark do not fill it, as for libghostty, whose blank printed with a background is
    /// empty too: here that cell equals an erased one, which is not.
    pub(crate) fn is_empty(&self, tables: &Tables) -> bool {
        self.content == Content::EMPTY
            && self.wide() == Wide::Narrow
            && (self.style == StyleId::DEFAULT || tables.style(self.style).bg == Color::Default)
    }

    /// The right half of a wide cluster: shows nothing, keeps the cluster's style.
    pub fn spacer_tail(style: StyleId) -> Cell {
        Cell::new(
            Content::EMPTY,
            style,
            CellFlags::NONE.with_wide(Wide::SpacerTail),
        )
    }

    /// The blank last cell of a wrapped row, left because a wide cluster did not fit.
    pub fn spacer_head(style: StyleId) -> Cell {
        Cell::new(
            Content::EMPTY,
            style,
            CellFlags::NONE.with_wide(Wide::SpacerHead),
        )
    }

    /// The same cell as a narrow one (a wide cell at a width of one column).
    #[must_use]
    pub fn narrowed(self) -> Cell {
        Cell::new(self.content, self.style, self.flags.with_wide(Wide::Narrow))
    }

    /// What the cell shows.
    pub const fn content(&self) -> Content {
        self.content
    }

    /// The scalar of a non-empty scalar cell.
    pub fn scalar(&self) -> Option<char> {
        self.content.as_scalar()
    }

    /// The cluster-pool index of a cluster cell.
    pub const fn cluster_index(&self) -> Option<u32> {
        self.content.cluster_index()
    }

    /// The flag bits.
    pub const fn flags(&self) -> CellFlags {
        self.flags
    }

    /// The pair position.
    pub fn wide(&self) -> Wide {
        self.flags.wide()
    }

    /// The style table index.
    pub const fn style(&self) -> StyleId {
        self.style
    }

    /// The OSC 133 mark.
    pub fn semantic(&self) -> Semantic {
        self.flags.semantic()
    }

    /// Whether the cell is DECSCA-protected.
    pub const fn protected(&self) -> bool {
        self.flags.protected()
    }
}
