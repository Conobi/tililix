//! IME preedit layout: where an input method's composition sits on the cursor row and
//! which clusters belong to the clause being converted. GTK- and Pango-free: the gtk
//! crate converts its attribute list into `PreeditInput`, the renderer draws the cells.

use std::ops::Range;

use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthChar;

/// Variation selector 16: asks for the emoji, two-column presentation.
const VS16: char = '\u{FE0F}';

/// What an input method asked of one span of the composition, as neutral booleans
/// (the gtk crate maps Pango attributes onto them).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PreeditFlags {
    /// A background colour.
    pub background: bool,
    /// Never marks the active clause alone: GTK main's Wayland context colours every
    /// hinted segment.
    pub foreground: bool,
    /// No Pango attribute maps here today; kept for an IM that reports reverse video.
    pub reverse: bool,
    /// Weight Bold or heavier: how GTK 4.22's Wayland context marks the clause being
    /// converted.
    pub bold: bool,
    /// A single underline.
    pub underline_single: bool,
    /// Double or error underline.
    pub underline_double: bool,
}

impl PreeditFlags {
    /// A background, reverse, bold or a double/error underline marks the clause being
    /// converted; a foreground colour or a single underline alone is the plain look.
    fn active(self) -> bool {
        self.background || self.reverse || self.bold || self.underline_double
    }
}

/// A composition as the input method reports it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PreeditInput {
    /// The composed text.
    pub text: String,
    /// Attribute spans in char (not byte) indices; may overlap, may run past the text.
    pub attrs: Vec<(Range<usize>, PreeditFlags)>,
    /// Caret as a char index; past the text means at its end.
    pub caret: Option<usize>,
}

/// How a preedit cell is drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PreeditStyle {
    /// Composed text outside the clause being converted: underlined.
    Plain,
    /// The clause being converted: highlighted.
    Active,
}

/// One grapheme cluster placed on the cursor row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreeditCell {
    /// Column of its left edge.
    pub col: u16,
    /// 1 or 2 columns.
    pub width: u8,
    /// The cluster.
    pub text: String,
    /// How it is drawn.
    pub style: PreeditStyle,
}

/// The visible part of a composition on the cursor row.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PreeditLayout {
    /// Left to right, side by side, within `0..cols`.
    pub cells: Vec<PreeditCell>,
    /// Left edge of the caret bar, in `0..=cols` (`cols`: the row's right edge); None
    /// without a caret.
    pub caret_col: Option<u16>,
}

/// A grapheme cluster of the composition before placement.
struct Cluster<'a> {
    text: &'a str,
    /// Char index of its first char.
    start: usize,
    /// 1 or 2.
    width: u8,
    style: PreeditStyle,
}

/// Lays a composition out on the cursor row, never wrapped: from `cursor_col`, shifted
/// left when it would cross the right edge (a wide cluster straddling the edge counts).
/// Wider than the row, it starts at column 0 with leading clusters dropped until the
/// caret (the end without a caret) fits, followed by as many clusters as the row holds.
/// Empty for a text with no visible cluster or a zero-column grid.
pub fn layout(input: &PreeditInput, cursor_col: u16, cols: u16) -> PreeditLayout {
    let clusters = clusters(input);
    let cols = usize::from(cols);
    if clusters.is_empty() || cols == 0 {
        return PreeditLayout::default();
    }
    let boundary = caret_boundary(input.caret, &clusters);
    let total = width(&clusters);
    if total <= cols {
        let start = usize::from(cursor_col).min(cols - total);
        return place(&clusters, 0..clusters.len(), start, boundary);
    }
    let keep = boundary.unwrap_or(clusters.len());
    let mut first = 0;
    while width(&clusters[first..keep]) > cols {
        first += 1;
    }
    let mut end = keep;
    while end < clusters.len() && width(&clusters[first..=end]) <= cols {
        end += 1;
    }
    place(&clusters, first..end, 0, boundary)
}

/// The text's extended grapheme clusters with their width and style; zero-width ones left out.
fn clusters(input: &PreeditInput) -> Vec<Cluster<'_>> {
    let mut out = Vec::new();
    let mut start = 0;
    for text in input.text.graphemes(true) {
        let end = start + text.chars().count();
        let width = cluster_width(text);
        if width > 0 {
            let active = input
                .attrs
                .iter()
                .any(|(span, flags)| flags.active() && span.start < end && start < span.end);
            out.push(Cluster {
                text,
                start,
                width,
                style: if active {
                    PreeditStyle::Active
                } else {
                    PreeditStyle::Plain
                },
            });
        }
        start = end;
    }
    out
}

/// The terminal's width of a cluster: its base char's (`unicode-width`, as the snapshot
/// sizes cells), 2 when it carries VS16; 0 for a control or zero-width base.
fn cluster_width(text: &str) -> u8 {
    let base = text.chars().next().and_then(|c| c.width()).unwrap_or(0);
    if base > 0 && text.contains(VS16) {
        2
    } else {
        // `base` is at most 2 for a char, so the cast cannot truncate.
        base.min(2) as u8
    }
}

/// Columns `clusters` take side by side.
fn width(clusters: &[Cluster<'_>]) -> usize {
    clusters.iter().map(|c| usize::from(c.width)).sum()
}

/// The caret as a cluster boundary: how many clusters start before it. A caret inside a
/// cluster sits after it.
fn caret_boundary(caret: Option<usize>, clusters: &[Cluster<'_>]) -> Option<usize> {
    caret.map(|caret| clusters.iter().take_while(|c| c.start < caret).count())
}

/// `clusters[shown]` side by side from `start_col`, the caret at cluster boundary `boundary`.
fn place(
    clusters: &[Cluster<'_>],
    shown: Range<usize>,
    start_col: usize,
    boundary: Option<usize>,
) -> PreeditLayout {
    let to_col = |col: usize| u16::try_from(col).unwrap_or(u16::MAX);
    let mut col = start_col;
    let cells = clusters[shown.clone()]
        .iter()
        .map(|c| {
            let cell = PreeditCell {
                col: to_col(col),
                width: c.width,
                text: c.text.to_owned(),
                style: c.style,
            };
            col += usize::from(c.width);
            cell
        })
        .collect();
    let caret_col = boundary.map(|b| {
        let b = b.clamp(shown.start, shown.end);
        to_col(start_col + width(&clusters[shown.start..b]))
    });
    PreeditLayout { cells, caret_col }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A composition of `text` with no attribute and no caret.
    fn input(text: &str) -> PreeditInput {
        PreeditInput {
            text: text.to_owned(),
            ..PreeditInput::default()
        }
    }

    /// `(col, width, text)` of each cell.
    fn placed(layout: &PreeditLayout) -> Vec<(u16, u8, &str)> {
        layout
            .cells
            .iter()
            .map(|c| (c.col, c.width, c.text.as_str()))
            .collect()
    }

    #[test]
    fn background_reverse_bold_and_double_underline_mark_the_active_clause() {
        let cases = [
            (
                PreeditFlags {
                    background: true,
                    ..PreeditFlags::default()
                },
                PreeditStyle::Active,
            ),
            // GTK main's Wayland context colours every hinted segment.
            (
                PreeditFlags {
                    foreground: true,
                    ..PreeditFlags::default()
                },
                PreeditStyle::Plain,
            ),
            (
                PreeditFlags {
                    reverse: true,
                    ..PreeditFlags::default()
                },
                PreeditStyle::Active,
            ),
            // GTK 4.22's Wayland context marks the clause being converted only in bold.
            (
                PreeditFlags {
                    bold: true,
                    ..PreeditFlags::default()
                },
                PreeditStyle::Active,
            ),
            (
                PreeditFlags {
                    underline_double: true,
                    ..PreeditFlags::default()
                },
                PreeditStyle::Active,
            ),
            (
                PreeditFlags {
                    underline_single: true,
                    ..PreeditFlags::default()
                },
                PreeditStyle::Plain,
            ),
            (PreeditFlags::default(), PreeditStyle::Plain),
        ];
        for (flags, style) in cases {
            let p = PreeditInput {
                text: "ab".to_owned(),
                attrs: vec![(0..1, flags)],
                caret: None,
            };
            let l = layout(&p, 0, 10);
            assert_eq!(l.cells[0].style, style, "{flags:?}");
            assert_eq!(l.cells[1].style, PreeditStyle::Plain, "outside the span");
        }
    }

    #[test]
    fn clusters_take_the_terminal_width_and_zero_width_ones_are_dropped() {
        // Wide CJK; U+2764 (narrow) + VS16; e + combining acute; BEL (no width); x.
        let l = layout(&input("日\u{2764}\u{FE0F}e\u{301}\u{7}x"), 0, 20);
        assert_eq!(
            placed(&l),
            vec![
                (0, 2, "日"),
                (2, 2, "\u{2764}\u{FE0F}"),
                (4, 1, "e\u{301}"),
                (5, 1, "x"),
            ]
        );
        assert_eq!(l.caret_col, None);
    }

    #[test]
    fn a_preedit_crossing_the_right_edge_shifts_left() {
        let p = PreeditInput {
            caret: Some(4),
            ..input("abcd")
        };
        let l = layout(&p, 8, 10);
        assert_eq!(
            placed(&l),
            vec![(6, 1, "a"), (7, 1, "b"), (8, 1, "c"), (9, 1, "d")]
        );
        assert_eq!(l.caret_col, Some(10), "caret at the right edge");
    }

    #[test]
    fn a_wide_cluster_with_one_column_left_shifts_left() {
        let l = layout(&input("日"), 9, 10);
        assert_eq!(placed(&l), vec![(8, 2, "日")]);
    }

    #[test]
    fn a_preedit_wider_than_the_row_keeps_a_caret_at_the_start_in_view() {
        let p = PreeditInput {
            caret: Some(0),
            ..input("abcdef")
        };
        let l = layout(&p, 2, 4);
        assert_eq!(
            placed(&l),
            vec![(0, 1, "a"), (1, 1, "b"), (2, 1, "c"), (3, 1, "d")]
        );
        assert_eq!(l.caret_col, Some(0));
    }

    #[test]
    fn a_preedit_wider_than_the_row_keeps_a_caret_at_the_end_in_view() {
        let p = PreeditInput {
            caret: Some(6),
            ..input("abcdef")
        };
        let l = layout(&p, 2, 4);
        assert_eq!(
            placed(&l),
            vec![(0, 1, "c"), (1, 1, "d"), (2, 1, "e"), (3, 1, "f")]
        );
        assert_eq!(l.caret_col, Some(4), "caret at the right edge");
        let no_caret = layout(&input("abcdef"), 2, 4);
        assert_eq!(
            placed(&no_caret),
            placed(&l),
            "no caret: the end stays in view"
        );
        assert_eq!(no_caret.caret_col, None);
    }
}
