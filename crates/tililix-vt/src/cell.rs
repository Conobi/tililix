//! Terminal cell and attribute types.
//!
//! Defines the data model for individual terminal cells, including their
//! character content, foreground/background colors, and style flags
//! (bold, italic, underline, etc.).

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
    /// Underlined text.
    pub underline: bool,
    /// Strikethrough text.
    pub strikethrough: bool,
    /// Inverse/reverse video (already resolved via color swap).
    pub inverse: bool,
    /// Dim/faint text.
    pub dim: bool,
}

/// A single cell in the terminal grid.
///
/// Each cell holds a grapheme cluster (the visible character or
/// characters) and its visual attributes.
#[derive(Debug, Clone)]
pub struct Cell {
    /// The grapheme cluster displayed in this cell.
    pub grapheme: String,
    /// Visual attributes (colors, bold, italic, etc.).
    pub attrs: CellAttributes,
}

impl Default for Cell {
    fn default() -> Self {
        Self {
            grapheme: " ".to_string(),
            attrs: CellAttributes::default(),
        }
    }
}

impl Cell {
    /// Update this cell's grapheme in-place, reusing the existing `String`
    /// heap allocation when the new value fits within the current capacity.
    ///
    /// Returns `true` if the grapheme actually changed.
    #[inline]
    pub fn update_grapheme(&mut self, new_grapheme: &str) -> bool {
        if self.grapheme == new_grapheme {
            return false;
        }
        self.grapheme.clear();
        self.grapheme.push_str(new_grapheme);
        true
    }

    /// Update this cell in-place from new grapheme + attrs, reusing the
    /// existing `String` allocation when possible.
    ///
    /// Returns `true` if anything changed.
    #[inline]
    pub fn update_in_place(&mut self, new_grapheme: &str, new_attrs: CellAttributes) -> bool {
        let grapheme_changed = self.update_grapheme(new_grapheme);
        let attrs_changed = self.attrs != new_attrs;
        if attrs_changed {
            self.attrs = new_attrs;
        }
        grapheme_changed || attrs_changed
    }
}
