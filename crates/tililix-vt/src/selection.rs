//! The terminal's own selection, read and written through grid refs that borrow the terminal:
//! the cell under a click, the logical line around it, the selection anchor's tracked cells,
//! and copy formatting. Viewport points go in; no scrollback-absolute row comes out.

use std::cmp::Ordering;

use crate::{ffi, Terminal};

/// Rows a logical line reads above and below the clicked row; a longer soft-wrapped line is cut.
pub const LOGICAL_LINE_MAX_ROWS: usize = 256;

/// A cell of the terminal's active screen, history included. It borrows the terminal and every
/// call that moves rows takes `&mut Terminal`, so the borrow checker rejects a ref kept across
/// one. Equality and order follow reading order.
#[derive(Clone, Copy)]
pub struct GridRef<'t> {
    terminal: &'t Terminal,
    raw: ffi::GhosttyGridRef,
}

impl GridRef<'_> {
    /// The cell's base character; `'\0'` for an empty cell and a wide character's second half.
    pub fn char(&self) -> char {
        char::from_u32(ffi::grid_ref_cell(&self.raw).0).unwrap_or('\0')
    }

    /// Whether the cell's row continues on the next one (a soft wrap).
    pub fn row_wraps(&self) -> bool {
        ffi::grid_ref_row_wraps(&self.raw)
    }

    /// The cell's viewport `(row, col)`; `None` while it is scrolled out of view.
    pub fn viewport_point(&self) -> Option<(usize, usize)> {
        let at = self.point(ffi::GHOSTTY_POINT_TAG_VIEWPORT)?;
        Some((at.y as usize, usize::from(at.x)))
    }

    /// The cell's coordinates in space `tag` of the active screen; a `SCREEN` point fails only
    /// for a cell of the other screen.
    fn point(&self, tag: i32) -> Option<ffi::GhosttyPointCoordinate> {
        ffi::terminal_point_from_grid_ref(self.terminal.raw_handle(), &self.raw, tag)
    }

    /// Whole-screen `(row, col)`: the reading-order key. Never leaves the crate.
    fn key(&self) -> Option<(u32, u16)> {
        self.point(ffi::GHOSTTY_POINT_TAG_SCREEN)
            .map(|at| (at.y, at.x))
    }

    /// Column `x` of the same row; the caller keeps `x` below the column count.
    fn at_col(self, x: u16) -> Self {
        let raw = ffi::GhosttyGridRef { x, ..self.raw };
        Self { raw, ..self }
    }
}

impl PartialEq for GridRef<'_> {
    fn eq(&self, other: &Self) -> bool {
        self.key() == other.key()
    }
}

impl Eq for GridRef<'_> {}

impl PartialOrd for GridRef<'_> {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for GridRef<'_> {
    fn cmp(&self, other: &Self) -> Ordering {
        self.key().cmp(&other.key())
    }
}

/// One soft-wrapped line as characters, one per cell (a wide character's second half carries
/// its character, an empty cell is `'\0'`), and the way back from an index to its cell.
pub struct LogicalLine<'t> {
    terminal: &'t Terminal,
    /// Whole-screen row of the first cell.
    first: u32,
    cols: u16,
    chars: Vec<char>,
    clicked: usize,
}

impl<'t> LogicalLine<'t> {
    /// One character per cell, rows joined.
    pub fn chars(&self) -> &[char] {
        &self.chars
    }

    /// Index of the cell the line was read for.
    pub fn clicked(&self) -> usize {
        self.clicked
    }

    /// The cell at index `i`; `None` past the end.
    pub fn grid_ref(&self, i: usize) -> Option<GridRef<'t>> {
        if i >= self.chars.len() {
            return None;
        }
        let cols = usize::from(self.cols);
        let x = u16::try_from(i % cols).ok()?;
        let y = self.first.checked_add(u32::try_from(i / cols).ok()?)?;
        self.terminal.cell(ffi::GHOSTTY_POINT_TAG_SCREEN, x, y)
    }
}

impl Terminal {
    /// Viewport cell `(row, col)` of the live screen; `None` outside the grid.
    pub fn grid_ref(&self, row: usize, col: usize) -> Option<GridRef<'_>> {
        if row >= self.rows() || col >= self.cols() {
            return None;
        }
        let (x, y) = (u16::try_from(col).ok()?, u32::try_from(row).ok()?);
        self.cell(ffi::GHOSTTY_POINT_TAG_VIEWPORT, x, y)
    }

    /// The soft-wrapped rows holding viewport cell `(row, col)`, read up into history and down,
    /// at most [`LOGICAL_LINE_MAX_ROWS`] rows each way; `None` outside the grid.
    pub fn logical_line_at(&self, row: usize, col: usize) -> Option<LogicalLine<'_>> {
        let (y, _) = self.grid_ref(row, col)?.key()?;
        let row_at = |y: u32| self.cell(ffi::GHOSTTY_POINT_TAG_SCREEN, 0, y);
        let wraps = |y: u32| row_at(y).is_some_and(|r| r.row_wraps());
        let max = LOGICAL_LINE_MAX_ROWS as u32;
        let mut first = y;
        while first > 0 && y - first < max && wraps(first - 1) {
            first -= 1;
        }
        let mut last = y;
        while last - y < max && wraps(last) && row_at(last + 1).is_some() {
            last += 1;
        }
        let cols = u16::try_from(self.cols()).ok()?;
        let mut chars = Vec::with_capacity((last - first + 1) as usize * usize::from(cols));
        for y in first..=last {
            let start = row_at(y)?;
            for x in 0..cols {
                let (codepoint, wide) = ffi::grid_ref_cell(&start.at_col(x).raw);
                chars.push(if wide == ffi::GHOSTTY_CELL_WIDE_SPACER_TAIL {
                    chars.last().copied().unwrap_or('\0')
                } else {
                    char::from_u32(codepoint).unwrap_or('\0')
                });
            }
        }
        let clicked = (y - first) as usize * usize::from(cols) + col;
        Some(LogicalLine {
            terminal: self,
            first,
            cols,
            chars,
            clicked,
        })
    }

    /// The cell at `(x, y)` in coordinate space `tag`.
    fn cell(&self, tag: i32, x: u16, y: u32) -> Option<GridRef<'_>> {
        let raw = ffi::terminal_grid_ref(self.raw_handle(), tag, x, y)?;
        Some(GridRef {
            terminal: self,
            raw,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 3 rows × 10 columns over `l0`..`l4`: `l0` and `l1` in history, `l2`..`l4` on screen.
    fn five_lines() -> Terminal {
        let mut t = Terminal::new(3, 10, 100).expect("terminal");
        t.feed(b"l0\r\nl1\r\nl2\r\nl3\r\nl4");
        t
    }

    #[test]
    fn a_grid_ref_reads_its_cell_and_viewport_point() {
        let t = five_lines();
        let r = t.grid_ref(1, 1).expect("on screen");
        assert_eq!(r.char(), '3');
        assert_eq!(r.viewport_point(), Some((1, 1)));
        assert!(!r.row_wraps());
        assert_eq!(
            t.grid_ref(0, 5).map(|r| r.char()),
            Some('\0'),
            "never written"
        );
        assert!(t.grid_ref(3, 0).is_none(), "below the grid");
        assert!(t.grid_ref(0, 10).is_none(), "right of the grid");
    }

    #[test]
    fn grid_refs_compare_in_reading_order() {
        let t = five_lines();
        let a = t.grid_ref(0, 5).expect("a");
        let b = t.grid_ref(1, 0).expect("b");
        let c = t.grid_ref(1, 0).expect("c");
        assert!(a < b && b == c);
        assert_eq!(b.max(a).viewport_point(), Some((1, 0)));
    }

    #[test]
    fn a_wrapped_row_says_so() {
        let mut t = Terminal::new(3, 4, 0).expect("terminal");
        t.feed(b"abcdef");
        assert!(t.grid_ref(0, 0).expect("row 0").row_wraps());
        assert!(!t.grid_ref(1, 0).expect("row 1").row_wraps());
    }

    #[test]
    fn a_logical_line_reads_its_first_rows_from_history() {
        let mut t = Terminal::new(3, 4, 100).expect("terminal");
        t.feed(b"abcdefghij\r\nx\r\ny");
        let line = t.logical_line_at(0, 1).expect("on screen");
        let text: String = line.chars().iter().collect();
        assert_eq!(text, "abcdefghij\0\0");
        assert_eq!(line.clicked(), 9);
        let first = line.grid_ref(0).expect("first cell");
        assert_eq!(
            (first.char(), first.viewport_point()),
            ('a', None),
            "in history"
        );
        assert_eq!(
            line.grid_ref(9).and_then(|r| r.viewport_point()),
            Some((0, 1))
        );
        assert!(line.grid_ref(12).is_none(), "past the end");
    }

    #[test]
    fn a_wide_characters_second_half_carries_its_character() {
        let mut t = Terminal::new(2, 6, 0).expect("terminal");
        t.feed("a日b".as_bytes());
        let line = t.logical_line_at(0, 2).expect("on screen");
        assert_eq!(&line.chars()[..4], &['a', '日', '日', 'b']);
    }

    #[test]
    fn a_logical_line_is_cut_at_its_row_bound() {
        let mut t = Terminal::new(4, 2, 2000).expect("terminal");
        t.feed(&[b'w'; 1200]);
        t.scroll_viewport_delta(-300);
        let line = t.logical_line_at(0, 0).expect("on screen");
        assert_eq!(line.chars().len(), (2 * LOGICAL_LINE_MAX_ROWS + 1) * 2);
        assert_eq!(line.clicked(), LOGICAL_LINE_MAX_ROWS * 2);
    }
}
