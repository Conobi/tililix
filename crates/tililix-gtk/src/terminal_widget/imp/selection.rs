//! Mouse selection (char, word, line; drag auto-scroll) written into the terminal, which owns
//! it; copy to the clipboard and PRIMARY; and the hovered link with the regex URLs of a row (the
//! OSC 8 lookup and the hover flow are in `links`).

use glib::subclass::prelude::*;
use gtk4::prelude::*;
use std::cell::{Cell, RefCell};
use tililix_core::bench::LockSite;
use tililix_core::selection::{hull, line_bounds, word_bounds};
use tililix_vt::selection::GridRef;
use tililix_vt::snapshot::{Snapshot, Viewport};
use tililix_vt::{Screen, Terminal};

use crate::url_detector;

/// The selection gesture, its drag auto-scroll, and the URL under the pointer. The selection
/// and its anchor live in the terminal.
pub(in crate::terminal_widget) struct SelectionState {
    /// Granularity set at press time (char, word, or line).
    pub(in crate::terminal_widget) selection_granularity: Cell<SelectionGranularity>,
    /// True while the primary button is held after a press that selects.
    pub(in crate::terminal_widget) is_selecting: Cell<bool>,
    /// Motion moves the selection's free end; false after a char press until the drag
    /// threshold is passed.
    pub(in crate::terminal_widget) extending: Cell<bool>,
    /// Logical x and viewport row of the last selecting press, for the drag threshold.
    pub(in crate::terminal_widget) press_at: Cell<(f64, usize)>,
    /// Timer that auto-scrolls while a drag is past the top or bottom edge.
    pub(in crate::terminal_widget) selection_scroll_source: RefCell<Option<glib::SourceId>>,
    /// Cached (direction, distance_rows); the timer restarts only on a change.
    pub(in crate::terminal_widget) selection_scroll_state: Cell<(isize, usize)>,
    /// Link under the mouse pointer, if any.
    pub(in crate::terminal_widget) hovered_url: RefCell<Option<HoveredUrl>>,
    /// URI buffers the OSC 8 lookups reuse.
    pub(in crate::terminal_widget) link_bufs: RefCell<super::links::LinkBuffers>,
    /// `(viewport row, col, generation)` of the last lookup that completed: a
    /// motion over the same cell of the same frame looks nothing up.
    pub(in crate::terminal_widget) last_probe: Cell<Option<(usize, usize, u64)>>,
    /// The last lookup timed out or read a viewport the frame does not show:
    /// the next copied frame runs it again.
    pub(in crate::terminal_widget) hover_pending: Cell<bool>,
    /// An idle retry of a pending lookup is queued.
    pub(in crate::terminal_widget) hover_retry_queued: Cell<bool>,
    /// Ctrl was held at the last pointer motion: a newly hovered link's pill
    /// shows without its delay.
    pub(in crate::terminal_widget) hover_ctrl: Cell<bool>,
    /// The pointer shape last set on the surface (it starts as `text`).
    pub(in crate::terminal_widget) cursor_name: Cell<&'static str>,
    /// The link under the last right-click that showed the context menu, when
    /// the hover had shown that same target; a right-click reported to a
    /// program tracking the mouse leaves it.
    pub(in crate::terminal_widget) context_link: RefCell<Option<super::links::PressedLink>>,
}

impl Default for SelectionState {
    fn default() -> Self {
        Self {
            selection_granularity: Cell::new(SelectionGranularity::Char),
            is_selecting: Cell::new(false),
            extending: Cell::new(false),
            press_at: Cell::new((0.0, 0)),
            selection_scroll_source: RefCell::new(None),
            selection_scroll_state: Cell::new((0, 0)),
            hovered_url: RefCell::new(None),
            link_bufs: RefCell::default(),
            last_probe: Cell::new(None),
            hover_pending: Cell::new(false),
            hover_retry_queued: Cell::new(false),
            hover_ctrl: Cell::new(false),
            cursor_name: Cell::new("text"),
            context_link: RefCell::new(None),
        }
    }
}

/// Granularity of the active selection drag.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::terminal_widget) enum SelectionGranularity {
    Char,
    Word,
    Line,
}

/// Viewport `cell` clamped onto `t`'s grid.
fn clamp(t: &Terminal, (row, col): (usize, usize)) -> (usize, usize) {
    (
        row.min(t.rows().saturating_sub(1)),
        col.min(t.cols().saturating_sub(1)),
    )
}

/// The cells a press or drag at viewport `cell` covers at `granularity`: the cell, its word, or
/// its logical line. A press on a blank cell takes the line for its word, as Tilix does.
fn bounds_at(
    t: &Terminal,
    cell: (usize, usize),
    granularity: SelectionGranularity,
    press: bool,
) -> Option<(GridRef<'_>, GridRef<'_>)> {
    let (row, col) = clamp(t, cell);
    if granularity == SelectionGranularity::Char {
        let at = t.grid_ref(row, col)?;
        return Some((at, at));
    }
    let line = t.logical_line_at(row, col)?;
    let (chars, i) = (line.chars(), line.clicked());
    let range = if granularity == SelectionGranularity::Line
        || (press && matches!(chars.get(i), Some('\0' | ' ')))
    {
        line_bounds(chars)
    } else {
        word_bounds(chars, i)
    };
    Some((line.grid_ref(*range.start())?, line.grid_ref(*range.end())?))
}

/// The viewport cell an auto-scroll in `direction` extends to: the top-left or bottom-right corner.
pub(super) fn edge(t: &Terminal, direction: isize) -> (usize, usize) {
    if direction < 0 {
        (0, 0)
    } else {
        (t.rows().saturating_sub(1), t.cols().saturating_sub(1))
    }
}

/// Drops the selection and its anchor; true when there was a selection.
pub(super) fn clear_in(t: &Terminal) -> bool {
    let had = t.has_selection();
    t.set_selection(None);
    t.set_anchor(None);
    had
}

/// The regex URL covering viewport cell `(row, col)` of `snap`, if any.
pub(super) fn url_at(snap: &Snapshot, row: usize, col: usize) -> Option<HoveredUrl> {
    if row >= snap.rows() {
        return None;
    }
    let (text, offsets) = extract_row_text_with_offsets(snap.screen(), row);
    url_detector::detect_urls(&text).into_iter().find_map(|m| {
        let start_col = byte_offset_to_col(&offsets, m.start);
        let end_col = byte_offset_to_col(&offsets, m.end);
        (col >= start_col && col < end_col).then(|| HoveredUrl {
            spans: vec![(row, start_col, end_col)],
            url: m.url,
            source: LinkSource::Regex,
            lines: (row, row),
            generation: snap.generation(),
            viewport: snap.viewport(),
        })
    })
}

/// Where a hovered link comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::terminal_widget) enum LinkSource {
    /// An OSC 8 hyperlink: its target is not its text, so the pill shows it.
    Osc8,
    /// A URL found in the row's text: its text is its target.
    Regex,
}

/// The link under the mouse pointer, and the frame it was read from.
#[derive(Debug, Clone, PartialEq)]
pub(in crate::terminal_widget) struct HoveredUrl {
    /// `(viewport row, first col, end col exclusive)`, top to bottom, never
    /// empty; one row for a regex URL.
    pub(in crate::terminal_widget) spans: Vec<(usize, usize, usize)>,
    /// The OSC 8 URI or the matched text; untrusted.
    pub(in crate::terminal_widget) url: String,
    pub(in crate::terminal_widget) source: LinkSource,
    /// First and last viewport rows the lookup read: an OSC 8 link's
    /// soft-wrapped line, a regex URL's row.
    pub(in crate::terminal_widget) lines: (usize, usize),
    /// `Snapshot::generation` of the drawn frame the lookup read.
    pub(in crate::terminal_widget) generation: u64,
    pub(in crate::terminal_widget) viewport: Viewport,
}

impl HoveredUrl {
    /// Whether viewport cell `(row, col)` is part of the link.
    pub(in crate::terminal_widget) fn contains(&self, row: usize, col: usize) -> bool {
        self.spans
            .iter()
            .any(|&(r, start, end)| r == row && (start..end).contains(&col))
    }

    /// Whether the link still describes `snap`: the frame it was read from,
    /// or the same viewport with none of its rows rewritten since, nor the
    /// row above them (wrapping it would extend the line upward).
    pub(in crate::terminal_widget) fn is_fresh(&self, snap: &Snapshot) -> bool {
        let (first, last) = self.lines;
        self.generation == snap.generation()
            || (self.viewport == snap.viewport()
                && !snap
                    .rows_changed_since(self.generation)
                    .any(|row| (first.saturating_sub(1)..=last).contains(&row)))
    }
}

/// Where the grid sits in the pane surface. Pointer coordinates arrive in
/// logical px over the whole surface, inset strip included; cells are in
/// device px from the grid origin, below the inset.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(in crate::terminal_widget) struct HitGeometry {
    pub(in crate::terminal_widget) scale: f64,
    pub(in crate::terminal_widget) top_inset_px: u32,
    pub(in crate::terminal_widget) size_px: (u32, u32),
    pub(in crate::terminal_widget) cell_px: (u32, u32),
}

impl HitGeometry {
    /// Logical surface point → device px from the grid origin; y < 0 in the inset strip.
    fn grid_px(&self, x: f64, y: f64) -> (f64, f64) {
        (
            x * self.scale,
            y * self.scale - f64::from(self.top_inset_px),
        )
    }

    /// Viewport `(row, col)` under a logical point, not clamped to the grid's
    /// far edges; `None` in the inset strip or before a font exists. A point
    /// left of the grid reads as column 0.
    pub(in crate::terminal_widget) fn cell_at(&self, x: f64, y: f64) -> Option<(usize, usize)> {
        let (cw, ch) = self.cell_px;
        if cw == 0 || ch == 0 {
            return None;
        }
        let (gx, gy) = self.grid_px(x, y);
        if gy < 0.0 {
            return None;
        }
        Some((
            (gy / f64::from(ch)) as usize,
            (gx.max(0.0) / f64::from(cw)) as usize,
        ))
    }

    /// The grid's top and bottom edges in logical surface px (auto-scroll bounds).
    pub(in crate::terminal_widget) fn grid_span_logical(&self) -> (f64, f64) {
        (
            f64::from(self.top_inset_px) / self.scale,
            f64::from(self.size_px.1) / self.scale,
        )
    }

    /// One cell's height in logical px (may be fractional).
    pub(in crate::terminal_widget) fn cell_height_logical(&self) -> f64 {
        f64::from(self.cell_px.1) / self.scale
    }

    /// Viewport cell `(row, col)` as `(x, y, width, height)` in logical
    /// surface px (widget px), rounded outward so the cell is fully inside.
    pub(in crate::terminal_widget) fn cell_rect_logical(
        &self,
        row: usize,
        col: usize,
    ) -> (i32, i32, i32, i32) {
        let (cw, ch) = (f64::from(self.cell_px.0), f64::from(self.cell_px.1));
        let inset = f64::from(self.top_inset_px);
        let logical = |device: f64| device / self.scale;
        let x = logical(col as f64 * cw).floor();
        let y = logical(inset + row as f64 * ch).floor();
        let right = logical((col + 1) as f64 * cw).ceil();
        let bottom = logical(inset + (row + 1) as f64 * ch).ceil();
        (x as i32, y as i32, (right - x) as i32, (bottom - y) as i32)
    }

    /// Device px below the inset strip: the screen the mouse encoder reports against.
    pub(in crate::terminal_widget) fn grid_area_px(&self) -> (u32, u32) {
        (
            self.size_px.0,
            self.size_px.1.saturating_sub(self.top_inset_px),
        )
    }

    /// The point the mouse encoder reports: device px from the grid origin, a
    /// point in the inset strip clamped onto the grid's top edge. A point
    /// outside the pane (a drag past its edge) stays outside, so the encoder
    /// reports it only while a button is held, as Ghostty does.
    pub(in crate::terminal_widget) fn encoder_point(&self, x: f64, y: f64) -> (f64, f64) {
        let (gx, gy) = self.grid_px(x, y);
        (gx, if y < 0.0 { gy } else { gy.max(0.0) })
    }
}

impl super::TerminalWidget {
    /// The grid's placement for hit-testing; `None` before the surface has a
    /// font and a scale.
    pub(in crate::terminal_widget) fn hit_geometry(&self) -> Option<HitGeometry> {
        let metrics = self.cell_metrics()?;
        let geometry = self.surface.borrow().as_ref()?.geometry();
        (geometry.scale > 0.0).then_some(HitGeometry {
            scale: geometry.scale,
            top_inset_px: geometry.top_inset_px,
            size_px: geometry.size_px,
            cell_px: (metrics.width, metrics.height),
        })
    }

    /// Starts a selection at viewport `cell` for a primary press with GTK's click count
    /// `n_press` (char, word, line). With Shift and a valid anchor it moves the free end there at
    /// the current granularity whatever the count (GTK may count a quick Shift+click after a
    /// double-click as a third press); without one, Shift+press is a plain press. A
    /// synchronized-output hold is ended first; the terminal is locked once.
    pub(crate) fn begin_selection(&self, cell: (usize, usize), n_press: i32, shift: bool) {
        self.end_hold_for_interaction();
        self.sel.is_selecting.set(true);
        self.with_terminal(LockSite::Selection, |t| {
            if shift && t.anchor().is_some() {
                self.sel.extending.set(true);
                self.extend_in(t, cell);
                return;
            }
            let granularity = match n_press {
                1 => SelectionGranularity::Char,
                2 => SelectionGranularity::Word,
                _ => SelectionGranularity::Line,
            };
            self.sel.selection_granularity.set(granularity);
            self.sel
                .extending
                .set(granularity != SelectionGranularity::Char);
            self.press_in(t, cell);
        });
        self.queue_draw();
    }

    /// A fresh press at viewport `cell` at the current granularity: the anchor goes there, and
    /// a word or line is selected; a char press selects nothing yet.
    fn press_in(&self, t: &Terminal, cell: (usize, usize)) {
        let granularity = self.sel.selection_granularity.get();
        let ends = bounds_at(t, cell, granularity, true);
        t.set_anchor(ends);
        t.set_selection(ends.filter(|_| granularity != SelectionGranularity::Char));
    }

    /// Moves the selection's free end to viewport `cell`: from the anchor's cell for a char
    /// drag, the union of the anchor and the word or line under `cell` otherwise. An anchor
    /// gone (pruned, other screen) makes it a fresh press.
    pub(super) fn extend_in(&self, t: &Terminal, cell: (usize, usize)) {
        let granularity = self.sel.selection_granularity.get();
        let Some(((a0, a1), (b0, b1))) = t.anchor().zip(bounds_at(t, cell, granularity, false))
        else {
            self.press_in(t, cell);
            return;
        };
        t.set_selection(Some(if granularity == SelectionGranularity::Char {
            (a0, b0)
        } else {
            hull((a0, a1), (b0, b1))
        }));
    }

    /// Whether the terminal has a selection.
    pub(crate) fn has_selection(&self) -> bool {
        self.with_terminal(LockSite::Selection, |t| t.has_selection())
            .unwrap_or(false)
    }

    /// The selection's text as copy formats it, read under the lock; `None` without a selection
    /// or when it is only blanks.
    pub(in crate::terminal_widget) fn selection_text(&self) -> Option<String> {
        let text = self
            .with_terminal(LockSite::Selection, |t| t.selection_text())
            .flatten();
        if text.is_some() {
            // Reading history rows decompresses their pages without moving the token.
            self.note_compression_restore();
        }
        text
    }

    /// Copies the terminal's selection, history included; the clipboard is set after the lock is
    /// released. The selection is kept, as in Ghostty's default (`selection-clear-on-copy =
    /// false`). A non-empty copy emits `copied`, which shows the copy toast; programs' clipboard
    /// writes emit it from their own path.
    pub(crate) fn copy_selection_to_clipboard(
        &self,
        widget: &crate::terminal_widget::TerminalWidget,
    ) {
        if let Some(text) = self.selection_text() {
            widget.clipboard().set_text(&text);
            log::debug!("copied {} bytes to clipboard", text.len());
            widget.emit_by_name::<()>("copied", &[]);
        }
    }

    /// Selects viewport cells `start` to `end`, as a drag would.
    #[cfg(test)]
    pub(crate) fn set_selection(&self, start: (usize, usize), end: (usize, usize)) {
        self.with_terminal(LockSite::Other, |t| {
            t.set_selection(t.grid_ref(start.0, start.1).zip(t.grid_ref(end.0, end.1)));
        });
    }

    /// The selection's span on a frame refreshed now, in viewport rows.
    #[cfg(test)]
    pub(crate) fn selection(&self) -> Option<tililix_vt::snapshot::SelectionSpan> {
        self.refresh_snapshot_blocking();
        self.snapshot().visible_selection()
    }

    /// Ends a selection drag without a release (cancelled sequence, missed release): motion no
    /// longer extends, auto-scroll stops, and a middle click pastes again. PRIMARY is left as is.
    pub(super) fn end_selection_drag(&self) {
        self.sel.is_selecting.set(false);
        self.sel.extending.set(false);
        self.stop_selection_scroll();
    }

    /// Whether the auto-scroll timer is installed.
    #[cfg(test)]
    pub(in crate::terminal_widget) fn selection_scroll_running_for_test(&self) -> bool {
        self.sel.selection_scroll_source.borrow().is_some()
    }

    /// Stop the selection auto-scroll timer if running.
    pub(super) fn stop_selection_scroll(&self) {
        if let Some(id) = self.sel.selection_scroll_source.borrow_mut().take() {
            id.remove();
        }
        self.sel.selection_scroll_state.set((0, 0));
    }

    /// Start or update the selection auto-scroll timer.
    ///
    /// Fixed 30ms interval, scroll amount = distance_rows per tick; each tick
    /// is a user scroll: bumps the search's user-scroll epoch.
    /// Only restarts when direction changes; distance is read live
    /// from `selection_scroll_state` each tick. A tick that stops the timer (drag over, terminal
    /// gone) clears the stored id first: removing a finished source makes glib panic.
    pub(super) fn start_selection_scroll(&self, direction: isize, distance_rows: usize) {
        let distance_rows = distance_rows.max(1);
        let prev = self.sel.selection_scroll_state.get();
        self.sel
            .selection_scroll_state
            .set((direction, distance_rows));

        // Only restart the timer when direction changes.
        if prev.0 == direction && self.sel.selection_scroll_source.borrow().is_some() {
            return;
        }
        self.stop_selection_scroll();
        self.sel
            .selection_scroll_state
            .set((direction, distance_rows));

        let weak = self.obj().downgrade();
        let source_id = glib::timeout_add_local(std::time::Duration::from_millis(30), move || {
            let Some(widget) = weak.upgrade() else {
                return glib::ControlFlow::Break;
            };
            let imp = widget.imp();
            let (dir, dist) = imp.sel.selection_scroll_state.get();
            let scroll_amount = (dist as isize).max(1) * dir.signum();
            let moved = imp.sel.is_selecting.get().then(|| {
                imp.with_terminal(LockSite::Selection, |t| {
                    let moved = super::age_inputs::measured_scroll(t, |t| {
                        t.scroll_viewport_delta(scroll_amount)
                    });
                    // The edge row comes from the live terminal, in the same lock section.
                    imp.extend_in(t, edge(t, dir));
                    moved
                })
            });
            let Some(moved) = moved.flatten() else {
                imp.sel.selection_scroll_source.take();
                imp.sel.selection_scroll_state.set((0, 0));
                return glib::ControlFlow::Break;
            };
            imp.note_viewport_move(moved);
            imp.sync_adjustment_from_terminal();
            imp.note_user_scroll();
            imp.queue_draw();
            glib::ControlFlow::Continue
        });
        *self.sel.selection_scroll_source.borrow_mut() = Some(source_id);
    }
}

/// Extract the text content of a single screen row, along with
/// cumulative byte offsets for URL column mapping.
///
/// Returns `(text, byte_offsets)` where `byte_offsets[col]` is the
/// byte offset in `text` where column `col` starts. A concealed, linked
/// (OSC 8) or empty cell reads as a space (`push_url_cell`): text drawn hidden
/// never becomes part of a hovered or opened URL, and a URL running into an
/// OSC 8 link ends where the link starts (copying a selection still gives the
/// real characters).
fn extract_row_text_with_offsets(screen: &Screen, row: usize) -> (String, Vec<usize>) {
    let cells = screen.row(row);
    let mut text = String::with_capacity(cells.len());
    let mut offsets = Vec::with_capacity(cells.len() + 1);
    for cell in cells {
        offsets.push(text.len());
        push_url_cell(cell, &mut text);
    }
    offsets.push(text.len());
    let trimmed_len = text.trim_end().len();
    text.truncate(trimmed_len);
    (text, offsets)
}

/// Appends `cell` as URL detection reads it: a concealed, OSC 8 linked or
/// empty cell reads as a space, so it ends a URL; a wide character's second
/// half adds nothing.
fn push_url_cell(cell: &tililix_vt::Cell, text: &mut String) {
    let before = text.len();
    if !cell.attrs.invisible && !cell.flags.contains(tililix_vt::CellFlags::HYPERLINK) {
        cell.write_grapheme(text);
    }
    if text.len() == before && !cell.flags.contains(tililix_vt::CellFlags::WIDE_CHAR_SPACER) {
        text.push(' ');
    }
}

/// Convert a byte offset in a row's text to a column index.
///
/// Uses the precomputed byte-offset vector from `extract_row_text_with_offsets`.
fn byte_offset_to_col(offsets: &[usize], byte_offset: usize) -> usize {
    match offsets.binary_search(&byte_offset) {
        Ok(col) => col,
        Err(col) => col.saturating_sub(1),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tililix_vt::snapshot::Snapshot;
    use tililix_vt::Terminal;

    /// The cursor cell's rect for the input method: the inset counts, and a
    /// fractional scale rounds outward so the whole cell is covered.
    #[test]
    fn a_cell_rect_rounds_outward_in_logical_px() {
        let hidpi = HitGeometry {
            scale: 2.0,
            top_inset_px: 40,
            size_px: (800, 600),
            cell_px: (16, 32),
        };
        assert_eq!(hidpi.cell_rect_logical(1, 3), (24, 36, 8, 16));
        let fractional = HitGeometry {
            scale: 1.25,
            top_inset_px: 0,
            size_px: (800, 600),
            cell_px: (9, 19),
        };
        assert_eq!(fractional.cell_rect_logical(0, 1), (7, 0, 8, 16));
    }

    #[test]
    fn url_under_a_viewport_cell() {
        let mut term = Terminal::without_scrollback(2, 40).expect("terminal");
        term.feed(b"see https://example.com now");
        let snap = term.snapshot();
        let url = url_at(&snap, 0, 6).expect("URL under col 6");
        assert_eq!(url.spans, [(0, 4, 23)]);
        assert_eq!(url.url, "https://example.com");
        assert!(url_at(&snap, 0, 1).is_none());
        assert!(url_at(&snap, 5, 6).is_none(), "row outside the grid");
    }

    #[test]
    fn a_concealed_suffix_is_cut_from_the_url() {
        let mut term = Terminal::without_scrollback(2, 60).expect("terminal");
        term.feed(b"see https://exa\x1b[8mmple.evil/x\x1b[28m now");
        let snap = term.snapshot();
        let url = url_at(&snap, 0, 6).expect("the visible part is a URL");
        assert_eq!(url.url, "https://exa", "nothing hidden reaches the URL");
        assert_eq!(url.spans, [(0, 4, 15)]);
        assert!(url_at(&snap, 0, 18).is_none(), "no URL under hidden text");
    }

    #[test]
    fn never_written_cells_break_a_url() {
        let mut term = Terminal::without_scrollback(2, 40).expect("terminal");
        term.feed(b"https://exa\x1b[3Cmple.evil/x");
        let snap = term.snapshot();
        let url = url_at(&snap, 0, 2).expect("the part before the gap");
        assert_eq!(url.url, "https://exa", "the gap ends the URL");
        assert_eq!(url.spans, [(0, 0, 11)]);
    }

    #[test]
    fn an_empty_cell_breaks_a_url_and_a_wide_spacer_does_not() {
        use tililix_vt::{Cell, CellFlags};
        let blank = |flags| Cell {
            c: '\0',
            flags,
            ..Cell::default()
        };
        let mut text = String::from("https://exa");
        push_url_cell(&blank(CellFlags::empty()), &mut text);
        assert_eq!(text, "https://exa ", "an empty cell ends the URL");
        push_url_cell(&blank(CellFlags::WIDE_CHAR_SPACER), &mut text);
        assert_eq!(
            text, "https://exa ",
            "a wide character's second half adds nothing"
        );
    }

    #[test]
    fn a_fully_concealed_url_is_no_url() {
        let mut term = Terminal::without_scrollback(2, 40).expect("terminal");
        term.feed(b"\x1b[8mhttps://example.com\x1b[28m");
        let snap = term.snapshot();
        for col in 0..19 {
            assert!(url_at(&snap, 0, col).is_none(), "col {col}");
        }
    }

    /// A URL running into an OSC 8 link is cut where the link starts; the
    /// link's own cells are never regex text.
    #[test]
    fn a_url_running_into_an_osc8_link_is_cut_at_the_link() {
        let mut term = Terminal::without_scrollback(2, 60).expect("terminal");
        term.feed(b"https://good.example/\x1b]8;;https://evil.example/\x1b\\../evil\x1b]8;;\x1b\\");
        let snap = term.snapshot();
        let url = url_at(&snap, 0, 3).expect("the plain part is a URL");
        assert_eq!(url.url, "https://good.example/");
        assert_eq!(url.spans, [(0, 0, 21)]);
        assert_eq!((url.source, url.lines), (LinkSource::Regex, (0, 0)));
        assert!(url_at(&snap, 0, 23).is_none(), "the link's cells");
    }

    /// One refresh into `snap`, through the render state, as the widget does.
    fn refresh(term: &mut Terminal, snap: &mut Snapshot) {
        let render = term.render_handle();
        let mut guard = render.lock();
        term.begin_snapshot(&mut guard, snap);
        guard.finish_snapshot(snap);
    }

    /// A hover stays fresh across frames that leave its rows alone, and goes
    /// stale when one of them changes.
    #[test]
    fn a_hover_stays_fresh_until_its_rows_change() {
        let mut term = Terminal::without_scrollback(4, 40).expect("terminal");
        let mut snap = Snapshot::new();
        term.feed(b"see https://example.com now\x1b[4;1H");
        refresh(&mut term, &mut snap);
        let url = url_at(&snap, 0, 6).expect("a URL");
        assert!(url.is_fresh(&snap), "the frame it was read from");
        term.feed(b"other");
        refresh(&mut term, &mut snap);
        assert!(url.is_fresh(&snap), "only another row changed");
        term.feed(b"\x1b[1;1Hx");
        refresh(&mut term, &mut snap);
        assert!(!url.is_fresh(&snap), "its row changed");
    }

    /// A row above the link that changes may now wrap into it: the hover is
    /// stale. The row below its line is not part of it.
    #[test]
    fn a_hover_goes_stale_when_the_row_above_changes() {
        let mut term = Terminal::without_scrollback(4, 40).expect("terminal");
        let mut snap = Snapshot::new();
        term.feed(b"\r\nsee https://example.com now\x1b[4;1H");
        refresh(&mut term, &mut snap);
        let url = url_at(&snap, 1, 6).expect("a URL");
        term.feed(b"\x1b[3;1Hbelow");
        refresh(&mut term, &mut snap);
        assert!(url.is_fresh(&snap), "the row below");
        term.feed(b"\x1b[1;1Habove");
        refresh(&mut term, &mut snap);
        assert!(!url.is_fresh(&snap), "the row above changed");
    }
}

#[cfg(test)]
mod hit_geometry_tests {
    use super::*;

    /// A 1000×800 px surface with 10×20 px cells and `inset` device px on top.
    fn geometry(scale: f64, inset: u32) -> HitGeometry {
        HitGeometry {
            scale,
            top_inset_px: inset,
            size_px: (1000, 800),
            cell_px: (10, 20),
        }
    }

    #[test]
    fn the_inset_strip_maps_to_no_cell() {
        let g = geometry(1.0, 34);
        assert_eq!(g.cell_at(5.0, 33.9), None);
        assert_eq!(g.cell_at(5.0, 34.0), Some((0, 0)));
    }

    #[test]
    fn cells_are_found_in_device_px_at_a_fractional_scale() {
        // 24.8 × 1.25 = 31 px → col 3; 67.2 × 1.25 − 43 = 41 px → row 2.
        let g = geometry(1.25, 43);
        assert_eq!(g.cell_at(24.8, 67.2), Some((2, 3)));
    }

    #[test]
    fn left_of_the_grid_reads_as_the_first_column() {
        assert_eq!(geometry(1.0, 0).cell_at(-5.0, 5.0), Some((0, 0)));
    }

    #[test]
    fn no_font_means_no_cell() {
        let mut g = geometry(1.0, 0);
        g.cell_px = (0, 0);
        assert_eq!(g.cell_at(5.0, 5.0), None);
    }

    #[test]
    fn the_grid_span_and_area_exclude_the_inset() {
        let g = geometry(1.25, 43);
        assert_eq!(g.grid_span_logical(), (34.4, 640.0));
        assert_eq!(g.grid_area_px(), (1000, 757));
        assert_eq!(g.cell_height_logical(), 16.0);
    }

    #[test]
    fn the_mouse_encoder_gets_device_px_from_the_grid_origin() {
        let g = geometry(2.0, 68);
        assert_eq!(g.encoder_point(10.0, 40.0), (20.0, 12.0));
        assert_eq!(g.encoder_point(5.0, 10.0), (10.0, 0.0), "inset strip");
        assert_eq!(
            g.encoder_point(-1.0, -1.0),
            (-2.0, -70.0),
            "outside the pane"
        );
    }
}
