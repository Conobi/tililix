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

    /// The `GHOSTTY_CELL_WIDE_*` kind of the cell.
    fn wide(&self) -> i32 {
        ffi::grid_ref_cell(&self.raw).1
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
/// its character, and so does the spacer head a wrapped one left at the row end, keeping it in
/// its word; an empty cell is `'\0'`), and the way back from an index to its cell.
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

/// A cell tracked through scrolling, pruning and reflow. Freeing one changes its terminal, so
/// it lives only in the terminal's anchor slot: replaced under a borrow of the terminal (inside
/// its lock), or dropped after the terminal is freed.
pub(crate) struct TrackedPoint(ffi::TrackedRef);

impl TrackedPoint {
    /// Tracks `at`; `None` when libghostty refuses.
    fn new(at: &GridRef<'_>) -> Option<Self> {
        let (y, x) = at.key()?;
        ffi::TrackedRef::new(at.terminal.raw_handle(), x, y).map(Self)
    }

    /// The tracked cell under a new borrow of `terminal`; `None` once it was pruned or reset
    /// away, or while it belongs to the screen `terminal` does not show.
    fn on_active_screen<'t>(&self, terminal: &'t Terminal) -> Option<GridRef<'t>> {
        let at = GridRef {
            terminal,
            raw: self.0.snapshot()?,
        };
        at.key().map(|_| at)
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
        let mut heads = Vec::new();
        for y in first..=last {
            let start = row_at(y)?;
            for x in 0..cols {
                // A stale row can be narrower than the terminal; its missing cells read as blank.
                let (codepoint, wide) = ffi::grid_ref_cell(&start.at_col(x).raw);
                if wide == ffi::GHOSTTY_CELL_WIDE_SPACER_HEAD {
                    heads.push(chars.len());
                }
                chars.push(if wide == ffi::GHOSTTY_CELL_WIDE_SPACER_TAIL {
                    chars.last().copied().unwrap_or('\0')
                } else {
                    char::from_u32(codepoint).unwrap_or('\0')
                });
            }
        }
        for i in heads {
            chars[i] = chars.get(i + 1).copied().unwrap_or('\0');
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

    /// Installs the selection from `start` to `end`, in either order (`None` clears it); an end
    /// on half a wide character takes all of it. An equal selection is not written again: every
    /// write makes libghostty redraw the whole screen. Refs of another terminal are ignored.
    /// Writing moves no row (it only replaces pins), so refs borrowed from `self` stay valid.
    pub fn set_selection<'r>(&self, ends: Option<(GridRef<'r>, GridRef<'r>)>) {
        let wanted = match ends {
            None => None,
            Some((a, b)) if !(self.owns(&a) && self.owns(&b)) => return,
            Some((a, b)) => Some(linear(a, b)),
        };
        let handle = self.raw_handle();
        let same = match (wanted.as_ref(), ffi::terminal_selection(handle)) {
            (None, None) => true,
            (Some(wanted), Some(installed)) => {
                ffi::terminal_selection_equal(handle, wanted, &installed)
            }
            _ => false,
        };
        if !same && !ffi::terminal_set_selection(handle, wanted.as_ref()) {
            log::debug!("libghostty-vt refused the selection write");
        }
    }

    /// Whether the active screen has a selection.
    pub fn has_selection(&self) -> bool {
        ffi::terminal_selection(self.raw_handle()).is_some()
    }

    /// Keeps `start` and `end` as the selection anchor, tracked through scrolling, pruning and
    /// reflow (`None` drops it): Shift+click and drags extend from this range.
    pub fn set_anchor<'r>(&self, ends: Option<(GridRef<'r>, GridRef<'r>)>) {
        let tracked = ends
            .filter(|(start, end)| self.owns(start) && self.owns(end))
            .and_then(|(start, end)| Some([TrackedPoint::new(&start)?, TrackedPoint::new(&end)?]));
        *self.selection_anchor.borrow_mut() = tracked;
    }

    /// The anchor's cells; `None` when unset, when one was pruned or reset away, or when it was
    /// set on the screen the terminal does not show now.
    pub fn anchor(&self) -> Option<(GridRef<'_>, GridRef<'_>)> {
        let slot = self.selection_anchor.borrow();
        let [start, end] = slot.as_ref()?;
        Some((start.on_active_screen(self)?, end.on_active_screen(self)?))
    }

    /// The selection as copy writes it: plain text of any length, history included, soft wraps
    /// joined, trailing blanks trimmed. `None` without a selection or when that leaves nothing.
    pub fn selection_text(&self) -> Option<String> {
        let bytes = ffi::terminal_selection_text(self.raw_handle())?;
        let text = String::from_utf8_lossy(&bytes).into_owned();
        (!text.is_empty()).then_some(text)
    }

    /// Whether `r` borrows this terminal.
    fn owns(&self, r: &GridRef<'_>) -> bool {
        std::ptr::eq(r.terminal, self)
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

/// `a` to `b` in reading order as a linear selection, each end widened to a whole wide character.
fn linear(a: GridRef<'_>, b: GridRef<'_>) -> ffi::GhosttySelection {
    let (mut start, mut end) = (a.min(b), a.max(b));
    if start.wide() == ffi::GHOSTTY_CELL_WIDE_SPACER_TAIL {
        start = start.at_col(start.raw.x.saturating_sub(1));
    }
    if end.wide() == ffi::GHOSTTY_CELL_WIDE_WIDE {
        end = end.at_col(end.raw.x.saturating_add(1));
    }
    ffi::GhosttySelection {
        start: start.raw,
        end: end.raw,
        rectangle: false,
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
    fn a_spacer_head_at_a_wrap_carries_the_wide_character_that_wrapped() {
        let mut t = Terminal::new(2, 4, 0).expect("terminal");
        t.feed("abc日d".as_bytes());
        let line = t.logical_line_at(1, 2).expect("on screen");
        assert_eq!(line.chars(), &['a', 'b', 'c', '日', '日', '日', 'd', '\0']);
        t.set_selection(line.grid_ref(0).zip(line.grid_ref(6)));
        assert_eq!(t.selection_text().as_deref(), Some("abc日d"));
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

    #[test]
    fn soft_wrapped_rows_copy_without_a_newline() {
        let mut t = Terminal::new(3, 5, 0).expect("terminal");
        t.feed(b"abcdefg\r\nh");
        t.set_selection(t.grid_ref(0, 0).zip(t.grid_ref(2, 0)));
        assert!(t.has_selection());
        assert_eq!(t.selection_text().as_deref(), Some("abcdefg\nh"));
        t.set_selection(None);
        assert!(!t.has_selection());
        assert_eq!(t.selection_text(), None);
    }

    #[test]
    fn an_end_on_half_a_wide_character_takes_all_of_it() {
        let mut t = Terminal::new(2, 10, 0).expect("terminal");
        t.feed("a日b本c".as_bytes());
        let tail = t.grid_ref(0, 2).expect("second half of 日");
        let head = t.grid_ref(0, 4).expect("first half of 本");
        t.set_selection(Some((head, tail)));
        assert_eq!(t.selection_text().as_deref(), Some("日b本"));
    }

    #[test]
    fn a_blank_selection_has_no_text() {
        let t = Terminal::new(3, 10, 0).expect("terminal");
        t.set_selection(t.grid_ref(1, 0).zip(t.grid_ref(1, 9)));
        assert!(t.has_selection());
        assert_eq!(t.selection_text(), None);
    }

    #[test]
    fn concealed_text_copies_as_its_characters() {
        let mut t = Terminal::new(2, 60, 0).expect("terminal");
        t.feed(b"see https://exa\x1b[8mmple.evil/x\x1b[28m now");
        t.set_selection(t.grid_ref(0, 0).zip(t.grid_ref(0, 59)));
        assert_eq!(
            t.selection_text().as_deref(),
            Some("see https://example.evil/x now")
        );
    }

    #[test]
    fn an_images_placeholder_cells_copy_as_blank_space() {
        let mut t = Terminal::new(4, 20, 0).expect("terminal");
        crate::kitty_graphics::enable_kitty_graphics(&mut t, 1024 * 1024).expect("kitty graphics");
        // A 1x1 image placed virtually over 3 cells, then its placeholders as
        // `kitten icat --unicode-placeholder` prints them: U+10EEEE, the row
        // mark and the column mark, with the image id (7) in the foreground.
        t.feed(b"\x1b_Ga=T,U=1,f=32,s=1,v=1,c=3,r=1,i=7,q=2;AAAA/w==\x1b\\");
        let cells = [
            "\u{10EEEE}\u{305}\u{305}",
            "\u{10EEEE}\u{305}\u{30D}",
            "\u{10EEEE}\u{305}\u{30E}",
        ];
        let image = format!("\x1b[38;5;7m{}\x1b[39m", cells.concat());
        t.feed(format!("ab{image}cd\r\n{image}\r\nend {image}").as_bytes());
        t.set_selection(t.grid_ref(0, 0).zip(t.grid_ref(2, 19)));
        let text = t.selection_text().expect("selected text");
        assert_eq!(text, "ab   cd\n\nend");
    }

    #[test]
    fn an_equal_selection_is_not_written_again() {
        use crate::snapshot::Snapshot;
        let mut t = Terminal::new(3, 10, 0).expect("terminal");
        t.feed(b"hello");
        let render = t.render_handle();
        let mut snap = Snapshot::new();
        let refresh = |t: &mut Terminal, snap: &mut Snapshot| {
            let mut guard = render.lock();
            t.begin_snapshot(&mut guard, snap);
            guard.finish_snapshot(snap);
            snap.rows_copied
        };
        refresh(&mut t, &mut snap);
        let select = |t: &Terminal| t.set_selection(t.grid_ref(0, 0).zip(t.grid_ref(0, 4)));
        select(&t);
        assert_eq!(
            refresh(&mut t, &mut snap),
            3,
            "a new selection redraws every row"
        );
        select(&t);
        assert_eq!(
            refresh(&mut t, &mut snap),
            0,
            "the same selection writes nothing"
        );
        t.set_selection(None);
        assert_eq!(refresh(&mut t, &mut snap), 3);
        t.set_selection(None);
        assert_eq!(
            refresh(&mut t, &mut snap),
            0,
            "clearing nothing writes nothing"
        );
    }

    /// A lazily widened terminal whose oldest rows are still stale: every row
    /// is a full-width link, so a read past a stale page's width would land on
    /// a later row's linked cells. The viewport is scrolled to the top.
    fn stale_linked_history() -> Terminal {
        let mut t = Terminal::new(10, 40, 0).expect("terminal");
        let mut bytes = Vec::new();
        for _ in 0..20_000 {
            bytes.extend(crate::osc8("https://a.example/", &"x".repeat(40)));
            bytes.extend(b"\r\n");
        }
        t.feed(&bytes);
        t.resize(10, 100).expect("wider");
        assert!(
            t.reflow_state().stale_rows > 0,
            "the resize reflowed everything"
        );
        t.scroll_viewport_delta(-1_000_000);
        t
    }

    #[test]
    fn a_stale_rows_padding_has_no_link() {
        let t = stale_linked_history();
        let mut buf = Vec::new();
        assert!(t.hyperlink_at(0, 39, &mut buf), "the last cell of the page");
        for col in [40, 41, 90, 99] {
            assert!(!t.hyperlink_at(0, col, &mut buf), "column {col} is padding");
            assert!(buf.is_empty());
        }
    }

    #[test]
    fn a_stale_rows_padding_reads_as_blank_cells() {
        let t = stale_linked_history();
        let edge = t.grid_ref(0, 39).expect("the last cell of the page");
        assert_eq!(edge.char(), 'x');
        for col in [40, 90, 99] {
            // libghostty refuses a point past the page, so step along the row instead.
            let cell = edge.at_col(col);
            assert_eq!(cell.char(), '\0', "column {col} is padding");
            assert_eq!(cell.wide(), ffi::GHOSTTY_CELL_WIDE_NARROW);
        }
    }

    #[test]
    fn refs_of_another_terminal_are_ignored() {
        let (a, b) = (five_lines(), five_lines());
        a.set_selection(b.grid_ref(0, 0).zip(b.grid_ref(0, 1)));
        assert!(!a.has_selection() && !b.has_selection());
    }

    #[test]
    fn the_anchor_follows_its_text_through_reflow() {
        let mut t = Terminal::new(4, 10, 100).expect("terminal");
        t.feed(b"0123456789abc\r\n");
        t.set_anchor(t.grid_ref(1, 1).map(|r| (r, r)));
        t.resize(4, 5).expect("narrower");
        assert_eq!(t.anchor().map(|(a, _)| a.char()), Some('b'));
        t.resize(4, 12).expect("wider");
        assert_eq!(t.anchor().map(|(a, _)| a.char()), Some('b'));
    }

    #[test]
    fn a_selection_from_the_anchor_spans_the_whole_history() {
        let mut t = Terminal::new(5, 20, 10_000).expect("terminal");
        let lines: Vec<String> = (0..3000).map(|i| format!("row {i}")).collect();
        t.feed(format!("{}\r\n", lines.join("\r\n")).as_bytes());
        t.scroll_viewport_delta(-100_000);
        t.set_anchor(t.grid_ref(0, 0).map(|r| (r, r)));
        t.scroll_viewport_bottom();
        let (start, _) = t.anchor().expect("the anchor survives scrolling");
        t.set_selection(Some((start, t.grid_ref(3, 19).expect("last line"))));
        assert_eq!(t.selection_text(), Some(lines.join("\n")));
    }

    #[test]
    fn an_anchor_on_the_other_screen_is_invalid() {
        let mut t = Terminal::new(3, 10, 100).expect("terminal");
        t.feed(b"primary");
        t.set_anchor(t.grid_ref(0, 0).map(|r| (r, r)));
        t.feed(b"\x1b[?1049h");
        assert!(
            t.anchor().is_none(),
            "a primary anchor under the alternate screen"
        );
        t.feed(b"\x1b[?1049l");
        assert!(t.anchor().is_some(), "back on its screen");
        t.feed(b"\x1b[?1049hvim");
        t.set_anchor(t.grid_ref(0, 0).map(|r| (r, r)));
        t.set_selection(t.grid_ref(0, 0).zip(t.grid_ref(0, 2)));
        t.feed(b"\x1b[?1049l");
        assert!(
            t.anchor().is_none(),
            "the alternate screen's anchor once it closed"
        );
        assert!(!t.has_selection(), "no selection survives the switch");
    }

    #[test]
    fn a_terminal_drops_with_its_anchor_set() {
        let t = five_lines();
        t.set_anchor(t.grid_ref(0, 0).zip(t.grid_ref(1, 1)));
        drop(t);
    }

    use proptest::prelude::*;

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(64))]

        #[test]
        fn output_and_resizes_below_the_limit_keep_the_selected_text(
            chunks in prop::collection::vec("[a-z ]{0,30}(\r\n)?", 1..20),
            widths in prop::collection::vec(4usize..30, 0..4),
        ) {
            let mut t = Terminal::new(6, 20, 10_000).expect("terminal");
            t.feed(b"first line\r\nsecond line\r\n");
            t.set_selection(t.grid_ref(0, 0).zip(t.grid_ref(1, 10)));
            let before = t.selection_text();
            prop_assert_eq!(before.as_deref(), Some("first line\nsecond line"));
            for (i, chunk) in chunks.iter().enumerate() {
                t.feed(chunk.as_bytes());
                if let Some(&cols) = widths.get(i) {
                    t.resize(6, cols).expect("resize");
                }
            }
            prop_assert_eq!(t.selection_text(), before);
        }
    }
}
