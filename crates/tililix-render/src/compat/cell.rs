//! The cell the renderer draws, resolved from an engine cell: colours are RGB, the palette,
//! bold-bright and inverse are already applied, and a cell without text keeps only its
//! background. Same fields and bit values the libghostty reader gave, so the draw code is unchanged.
//!
//! A compact representation: a single `char` for the primary codepoint plus an
//! overflow `Arc<Vec<char>>` for rare multi-codepoint grapheme clusters.
//! (`Arc<Vec<char>>` is a thin pointer (8 bytes) vs `Arc<[char]>` which is
//! a fat pointer (16 bytes), keeping `Cell` at ≤32 bytes.)

use std::sync::Arc;

/// A color value for terminal cells.
///
/// Colors are either the terminal's default or a pre-resolved 24-bit RGB.
/// Palette lookups are resolved during screen synchronization so that
/// consumers of this type never need to deal with palette indices.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub enum Color {
    /// Use the terminal's default foreground or background color.
    #[default]
    Default,
    /// A 24-bit truecolor value (r, g, b).
    Rgb(u8, u8, u8),
}

/// Underline style (SGR 4, 4:0–4:5, 21, 24). One byte, so `Cell` stays within 32 bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[repr(u8)]
pub enum Underline {
    #[default]
    None,
    Single,
    Double,
    Curly,
    Dotted,
    Dashed,
}

/// Visual attributes for a terminal cell.
///
/// Tracks foreground/background colors and text decoration flags.
/// All fields default to their "off" / "default" state.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CellAttributes {
    /// Foreground color.
    pub fg: Color,
    /// Background color.
    pub bg: Color,
    /// Bold text.
    pub bold: bool,
    /// Italic text.
    pub italic: bool,
    pub underline: Underline,
    /// SGR 58 underline colour, palette indices already resolved; `Default` (SGR 59 or
    /// never set) means the underline takes the text colour. Never swapped by inverse.
    pub underline_color: Color,
    /// Strikethrough text.
    pub strikethrough: bool,
    /// Inverse/reverse video (already resolved via color swap).
    pub inverse: bool,
    /// Dim/faint text.
    pub dim: bool,
    /// Concealed (SGR 8): drawn hidden; the character stays for copying.
    pub invisible: bool,
}

/// Bitflags for cell-level rendering hints.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct CellFlags(u8);

impl CellFlags {
    /// This cell's glyph spans 2 columns.
    pub const WIDE_CHAR: Self = Self(1 << 0);
    /// Trailing column of a wide char; skip in rendering.
    pub const WIDE_CHAR_SPACER: Self = Self(1 << 1);
    /// Multi-codepoint grapheme; read full cluster from `extra`.
    pub const HAS_EXTRA: Self = Self(1 << 2);
    /// Final `attrs.fg` is the terminal's default foreground (no SGR fg, no inverse).
    pub const FG_IS_DEFAULT_FG: Self = Self(1 << 3);
    /// Final `attrs.fg` is the default background (inverse of a cell with no SGR bg).
    pub const FG_IS_DEFAULT_BG: Self = Self(1 << 4);
    /// Final `attrs.bg` is the default foreground (inverse of a cell with no SGR fg).
    pub const BG_IS_DEFAULT_FG: Self = Self(1 << 5);
    /// The cell carries an OSC 8 link; its URI is read from the live
    /// terminal with `Terminal::hyperlink_at`, never copied here.
    pub const HYPERLINK: Self = Self(1 << 6);
    /// With `WIDE_CHAR_SPACER`: the last column of a row whose wide char did not fit
    /// and wrapped to the next row (its first half is there, not on the left).
    pub const WIDE_CHAR_SPACER_HEAD: Self = Self(1 << 7);

    /// Empty flags (no bits set).
    pub const fn empty() -> Self {
        Self(0)
    }

    /// Whether all bits in `other` are set in `self`.
    pub const fn contains(self, other: Self) -> bool {
        self.0 & other.0 == other.0
    }

    /// Set all bits in `other`.
    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }
}

impl std::ops::BitOr for CellFlags {
    type Output = Self;
    fn bitor(self, rhs: Self) -> Self {
        Self(self.0 | rhs.0)
    }
}

/// A single cell in the terminal grid.
/// The renderer's name for it is `Cell`, an alias of this type.
///
/// Stores a primary codepoint inline (4 bytes) and overflows
/// multi-codepoint grapheme clusters to a shared `Arc<Vec<char>>`.
/// Over 99% of cells use only the inline `c` field.
#[derive(Debug, Clone, PartialEq)]
pub struct ResolvedCell {
    /// Primary Unicode scalar value. Space for blank cells, '\0' for spacers.
    pub c: char,
    /// Rendering hint flags (wide char, spacer, multi-codepoint).
    pub flags: CellFlags,
    /// Visual attributes (colors, bold, italic, etc.).
    pub attrs: CellAttributes,
    /// Full grapheme cluster for multi-codepoint cells. `None` for >99% of cells.
    pub extra: Option<Arc<Vec<char>>>,
}

impl Default for ResolvedCell {
    fn default() -> Self {
        Self {
            c: ' ',
            flags: CellFlags::empty(),
            attrs: CellAttributes::default(),
            extra: None,
        }
    }
}

impl ResolvedCell {
    /// Push this cell's grapheme into a reusable buffer.
    ///
    /// The caller clears the buffer between cells. Avoids per-cell
    /// allocation in the rendering hot path.
    pub fn write_grapheme(&self, buf: &mut String) {
        if self.flags.contains(CellFlags::HAS_EXTRA) {
            if let Some(ref extra) = self.extra {
                for &ch in extra.iter() {
                    buf.push(ch);
                }
                return;
            }
        }
        if self.c != '\0' {
            buf.push(self.c);
        }
    }

    /// Whether this cell has visible text content.
    pub fn has_text(&self) -> bool {
        (self.c != '\0' && self.c != ' ') || self.flags.contains(CellFlags::HAS_EXTRA)
    }

    /// The codepoint a program prints where a Kitty image should show.
    pub const IMAGE_PLACEHOLDER: char = '\u{10EEEE}';

    /// Whether this cell is a Kitty Unicode placeholder. Its colours carry the image and
    /// placement ids, so it must never be drawn as text.
    pub fn is_image_placeholder(&self) -> bool {
        self.c == Self::IMAGE_PLACEHOLDER
    }

    /// Update this cell in-place. Returns `true` if anything changed.
    #[inline]
    pub fn update(
        &mut self,
        c: char,
        flags: CellFlags,
        attrs: CellAttributes,
        extra: Option<Arc<Vec<char>>>,
    ) -> bool {
        let changed =
            self.c != c || self.flags != flags || self.attrs != attrs || self.extra != extra;
        if changed {
            self.c = c;
            self.flags = flags;
            self.attrs = attrs;
            self.extra = extra;
        }
        changed
    }
}

/// The renderer's name for a resolved cell.
pub type Cell = ResolvedCell;

/// DECSCUSR shape as the renderer and the shaders know it; the engine has no hollow shape.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CursorShape {
    Bar,
    Block,
    Underline,
    BlockHollow,
}

/// The cursor in frame cells; `visible` and `blinking` are terminal modes, not the blink phase.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CursorSnapshot {
    pub row: usize,
    pub col: usize,
    pub shape: CursorShape,
    pub visible: bool,
    pub blinking: bool,
}

/// What the renderer and the pointer read of the modes at the last capture.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SnapshotModes {
    pub reverse_video: bool,
    pub mouse_tracking: bool,
    pub alt_screen: bool,
    pub cursor_pending_wrap: bool,
}

/// One highlighted run on a frame row, columns `first..=last`; the selected match draws over plain ones.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SearchRun {
    pub row: usize,
    pub first: usize,
    pub last: usize,
    pub selected: bool,
}
