//! Mouse selection (char, word, line; drag auto-scroll), copy to the
//! clipboard, and the hovered link with the regex URLs of a row (the OSC 8
//! lookup and the hover flow are in `links`).

use glib::subclass::prelude::*;
use gtk4::prelude::*;
use std::cell::{Cell, RefCell};
use tililix_core::bench::LockSite;
use tililix_vt::snapshot::{Snapshot, Viewport};
use tililix_vt::Screen;

use crate::url_detector;

/// The selection (absolute `(row, col)` ends), its drag auto-scroll, and the
/// URL under the pointer.
pub(in crate::terminal_widget) struct SelectionState {
    /// Grid position where the current drag selection began.
    pub(in crate::terminal_widget) selection_start: RefCell<Option<GridPos>>,
    /// Grid position where the current drag selection ends.
    pub(in crate::terminal_widget) selection_end: RefCell<Option<GridPos>>,
    /// Anchor range a double/triple-click drag extends from.
    pub(in crate::terminal_widget) selection_anchor: RefCell<Option<SelectionRange>>,
    /// Granularity set at press time (char, word, or line).
    pub(in crate::terminal_widget) selection_granularity: Cell<SelectionGranularity>,
    /// True while the primary button is held and a selection drag is active.
    pub(in crate::terminal_widget) is_selecting: Cell<bool>,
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
            selection_start: RefCell::new(None),
            selection_end: RefCell::new(None),
            selection_anchor: RefCell::new(None),
            selection_granularity: Cell::new(SelectionGranularity::Char),
            is_selecting: Cell::new(false),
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

/// A grid position as `(row, col)`.
pub(in crate::terminal_widget) type GridPos = (usize, usize);

/// A selection range as `(start, end)` grid positions.
pub(in crate::terminal_widget) type SelectionRange = (GridPos, GridPos);

/// Granularity of the active selection drag.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::terminal_widget) enum SelectionGranularity {
    Char,
    Word,
    Line,
}

/// Test whether a character is a "word" character for double-click selection.
///
/// Matches VTE/Tilix behavior: alphanumeric characters plus the default
/// `word_char_exceptions` set (`-#%&+,./=?@\_~·`) are word characters.
/// Everything else (whitespace, brackets, quotes, pipe, etc.) is a
/// word boundary.
fn is_word_char(c: char) -> bool {
    c.is_alphanumeric() || "-#%&+,./=?@\\_~·".contains(c)
}

/// Word bounds at absolute `(abs_row, col)` in `snap`: a run of
/// [`is_word_char`] cells, or the single cell when it is not one. `None` when
/// the row is outside the copied viewport.
fn word_bounds(snap: &Snapshot, abs_row: usize, col: usize) -> Option<SelectionRange> {
    let row = snap.to_viewport_row(abs_row)?;
    let cells = snap.screen().row(row);
    let last = cells.len().checked_sub(1)?;
    let col = col.min(last);
    let word = |c: usize| is_word_char(cells[c].c);
    if !word(col) {
        return Some(((abs_row, col), (abs_row, col)));
    }
    let mut start = col;
    while start > 0 && word(start - 1) {
        start -= 1;
    }
    let mut end = col;
    while end < last && word(end + 1) {
        end += 1;
    }
    Some(((abs_row, start), (abs_row, end)))
}

/// The text under an absolute selection in `snap`, clamped to its viewport
/// (copy never reaches beyond the visible screen). Rows join with `\n`
/// unless soft-wrapped; trailing blanks of each row are trimmed.
fn selection_text(snap: &Snapshot, a: GridPos, b: GridPos) -> String {
    let ((abs_sr, sc), (abs_er, ec)) = if a <= b { (a, b) } else { (b, a) };
    let (rows, cols) = (snap.rows(), snap.cols());
    if rows == 0 || cols == 0 {
        return String::new();
    }
    let vp = snap.viewport().offset as usize;
    let start_row = abs_sr.saturating_sub(vp).min(rows - 1);
    let end_row = abs_er.saturating_sub(vp).min(rows - 1);
    let (start_col, end_col) = (sc.min(cols - 1), ec.min(cols - 1));
    let screen = snap.screen();
    let mut result = String::new();
    for row in start_row..=end_row {
        let (from, to) = if start_row == end_row {
            (start_col, end_col)
        } else if row == start_row {
            (start_col, cols - 1)
        } else if row == end_row {
            (0, end_col)
        } else {
            (0, cols - 1)
        };
        for col in from..=to {
            screen.cell(row, col).write_grapheme(&mut result);
        }
        let trimmed = result.trim_end().len();
        result.truncate(trimmed);
        if row < end_row && !screen.is_row_wrapped(row) {
            result.push('\n');
        }
    }
    result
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

/// Whether absolute `(abs_row, col)` holds no character, so a double-click
/// there selects the line. Cells outside the copied viewport count as blank.
fn is_blank_at(snap: &Snapshot, abs_row: usize, col: usize) -> bool {
    snap.to_viewport_row(abs_row)
        .and_then(|row| snap.screen().row(row).get(col))
        .is_none_or(|cell| cell.c == '\0' || cell.c == ' ')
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
    /// Scrollback-absolute row at the top of the drawn frame (0 before the first refresh).
    pub(in crate::terminal_widget) fn viewport_offset(&self) -> usize {
        self.snapshot().viewport().offset as usize
    }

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

    /// Logical surface point → absolute `(row, col)` on the drawn frame,
    /// clamped to its grid; `None` in the inset strip, before a font, or
    /// before the first refresh.
    pub(in crate::terminal_widget) fn pixel_to_grid(&self, x: f64, y: f64) -> Option<GridPos> {
        let (row, col) = self.hit_geometry()?.cell_at(x, y)?;
        let snap = self.snapshot();
        let (rows, cols) = (snap.rows(), snap.cols());
        if rows == 0 || cols == 0 {
            return None;
        }
        Some((
            snap.viewport().offset as usize + row.min(rows - 1),
            col.min(cols - 1),
        ))
    }

    /// Word bounds at absolute `(row, col)` on the drawn frame.
    fn word_bounds_at(&self, abs_row: usize, col: usize) -> Option<SelectionRange> {
        word_bounds(&self.snapshot(), abs_row, col)
    }

    /// Selects the word at the absolute position, or the whole line when the
    /// cell is blank (Tilix/VTE behaviour).
    fn select_word(&self, abs_row: usize, col: usize) {
        if is_blank_at(&self.snapshot(), abs_row, col) {
            self.select_line(abs_row);
            return;
        }
        let Some((start, end)) = self.word_bounds_at(abs_row, col) else {
            return;
        };
        *self.sel.selection_start.borrow_mut() = Some(start);
        *self.sel.selection_end.borrow_mut() = Some(end);
        *self.sel.selection_anchor.borrow_mut() = Some((start, end));
        self.queue_draw();
    }

    /// Selects the entire row and stores the anchor for line-wise drag extension.
    fn select_line(&self, abs_row: usize) {
        let last_col = self.snapshot().cols().saturating_sub(1);
        let (start, end) = ((abs_row, 0), (abs_row, last_col));
        *self.sel.selection_start.borrow_mut() = Some(start);
        *self.sel.selection_end.borrow_mut() = Some(end);
        *self.sel.selection_anchor.borrow_mut() = Some((start, end));
        self.queue_draw();
    }

    /// Extend multi-click selection to the pointer position.
    ///
    /// For double-click-drag, extends word-by-word from the anchor.
    /// For triple-click-drag, extends line-by-line from the anchor.
    fn extend_multiclick_selection(&self, row: usize, col: usize, click_count: i32) {
        let Some((anchor_start, anchor_end)) = *self.sel.selection_anchor.borrow() else {
            return;
        };

        let (cur_start, cur_end) = if click_count >= 3 {
            // Line-wise: full line at the current row.
            let last_col = self.snapshot().cols().saturating_sub(1);
            ((row, 0), (row, last_col))
        } else {
            // Word-wise: word boundaries at the current position.
            let Some(bounds) = self.word_bounds_at(row, col) else {
                return;
            };
            bounds
        };

        // Union the anchor range with the current range.
        let sel_start = anchor_start.min(cur_start);
        let sel_end = anchor_end.max(cur_end);

        *self.sel.selection_start.borrow_mut() = Some(sel_start);
        *self.sel.selection_end.borrow_mut() = Some(sel_end);
        self.queue_draw();
    }

    /// Starts or extends a selection for a primary-button press at `pos`
    /// (absolute `(row, col)`), `n_press` being GTK's click count.
    ///
    /// Shift+press with an anchor keeps that anchor and the current
    /// granularity and moves the free end to `pos`, as in Tilix and
    /// Ghostty; a drag that follows keeps extending. GTK may count a
    /// quick Shift+click after a double-click as a triple-click, so
    /// `n_press` is ignored in that case.
    ///
    /// A synchronized-output hold is ended first, then the snapshot is
    /// refreshed, so word and line bounds come from the live frame.
    pub(crate) fn begin_selection(&self, pos: (usize, usize), n_press: i32, shift: bool) {
        self.end_hold_for_interaction();
        self.refresh_snapshot_blocking();
        self.sel.is_selecting.set(true);
        if shift && self.sel.selection_start.borrow().is_some() {
            self.extend_selection_to(pos.0, pos.1);
            return;
        }
        match n_press {
            1 => {
                self.clear_selection();
                *self.sel.selection_start.borrow_mut() = Some(pos);
                self.sel
                    .selection_granularity
                    .set(SelectionGranularity::Char);
            }
            2 => {
                self.select_word(pos.0, pos.1);
                self.sel
                    .selection_granularity
                    .set(SelectionGranularity::Word);
            }
            _ => {
                self.select_line(pos.0);
                self.sel
                    .selection_granularity
                    .set(SelectionGranularity::Line);
            }
        }
    }

    /// Moves the selection's free end to `(row, col)`, snapped to the
    /// current granularity.
    pub(super) fn extend_selection_to(&self, row: usize, col: usize) {
        match self.sel.selection_granularity.get() {
            SelectionGranularity::Char => {
                *self.sel.selection_end.borrow_mut() = Some((row, col));
                self.queue_draw();
            }
            SelectionGranularity::Word => self.extend_multiclick_selection(row, col, 2),
            SelectionGranularity::Line => self.extend_multiclick_selection(row, col, 3),
        }
    }

    /// Whether any text is currently selected.
    pub(crate) fn has_selection(&self) -> bool {
        self.sel.selection_start.borrow().is_some() && self.sel.selection_end.borrow().is_some()
    }

    /// Selects from `start` to `end` (absolute `(row, col)`), as a mouse
    /// drag would.
    #[cfg(test)]
    pub(crate) fn set_selection(&self, start: (usize, usize), end: (usize, usize)) {
        *self.sel.selection_start.borrow_mut() = Some(start);
        *self.sel.selection_end.borrow_mut() = Some(end);
    }

    /// The selection as `(start, end)`, in press order.
    #[cfg(test)]
    pub(crate) fn selection(&self) -> Option<SelectionRange> {
        Some((
            (*self.sel.selection_start.borrow())?,
            (*self.sel.selection_end.borrow())?,
        ))
    }

    /// Clear the active selection and request a redraw.
    pub(super) fn clear_selection(&self) {
        let had_selection = self.sel.selection_start.borrow().is_some();
        *self.sel.selection_start.borrow_mut() = None;
        *self.sel.selection_end.borrow_mut() = None;
        *self.sel.selection_anchor.borrow_mut() = None;
        if had_selection {
            self.queue_draw();
        }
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
    /// Fixed 30ms interval, scroll amount = distance_rows per tick.
    /// Only restarts when direction changes; distance is read live
    /// from `selection_scroll_state` each tick.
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
        let granularity = self.sel.selection_granularity.get();
        let source_id = glib::timeout_add_local(std::time::Duration::from_millis(30), move || {
            let Some(widget) = weak.upgrade() else {
                return glib::ControlFlow::Break;
            };
            let imp = widget.imp();
            if !imp.sel.is_selecting.get() {
                return glib::ControlFlow::Break;
            }

            let (dir, dist) = imp.sel.selection_scroll_state.get();
            let scroll_amount = (dist as isize).max(1) * dir.signum();
            let Some(moved) = imp.with_terminal(LockSite::Selection, |t| {
                super::age_inputs::measured_scroll(t, |t| t.scroll_viewport_delta(scroll_amount))
            }) else {
                return glib::ControlFlow::Break;
            };
            imp.note_viewport_move(moved);
            imp.sync_adjustment_from_terminal();
            // Extend against the rows the next frame will show.
            imp.refresh_snapshot_blocking();
            let (vp, rows, cols) = {
                let snap = imp.snapshot();
                (snap.viewport().offset as usize, snap.rows(), snap.cols())
            };
            imp.extend_selection_to_edge(dir, granularity, vp, rows, cols);
            imp.queue_draw();
            glib::ControlFlow::Continue
        });
        *self.sel.selection_scroll_source.borrow_mut() = Some(source_id);
    }

    /// Extend the selection to the viewport edge in the given direction.
    pub(super) fn extend_selection_to_edge(
        &self,
        direction: isize,
        granularity: SelectionGranularity,
        vp: usize,
        rows: usize,
        cols: usize,
    ) {
        let (edge_row, edge_col) = if direction < 0 {
            (vp, 0)
        } else {
            (vp + rows.saturating_sub(1), cols.saturating_sub(1))
        };
        match granularity {
            SelectionGranularity::Char => {
                *self.sel.selection_end.borrow_mut() = Some((edge_row, edge_col));
            }
            SelectionGranularity::Word => {
                self.extend_multiclick_selection(edge_row, edge_col, 2);
            }
            SelectionGranularity::Line => {
                self.extend_multiclick_selection(edge_row, edge_col, 3);
            }
        }
    }
    /// Copies the text the drawn frame shows under the selection (the
    /// snapshot, not the live terminal), clamped to its viewport. The
    /// selection is kept, as in Ghostty's default (`selection-clear-on-copy = false`).
    /// A non-empty copy emits `copied`, which shows the copy toast; programs'
    /// clipboard writes emit it from their own path.
    pub(crate) fn copy_selection_to_clipboard(
        &self,
        widget: &crate::terminal_widget::TerminalWidget,
    ) {
        let (Some(start), Some(end)) = (
            *self.sel.selection_start.borrow(),
            *self.sel.selection_end.borrow(),
        ) else {
            return;
        };
        let text = selection_text(&self.snapshot(), start, end);
        if !text.is_empty() {
            widget.clipboard().set_text(&text);
            log::debug!("copied {} bytes to clipboard", text.len());
            widget.emit_by_name::<()>("copied", &[]);
        }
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

    /// 3 rows over 5 numbered lines, scrolled up one row: rows l1, l2, l3.
    fn scrolled() -> Snapshot {
        let mut term = Terminal::new(3, 10, 100).expect("terminal");
        term.feed(b"l0\r\nl1\r\nl2\r\nl3\r\nl4");
        term.scroll_viewport_delta(-1);
        let snap = term.snapshot();
        assert_eq!(snap.viewport().offset, 1, "test premise");
        snap
    }

    #[test]
    fn word_bounds_use_the_snapshot_viewport() {
        let snap = scrolled();
        assert_eq!(word_bounds(&snap, 1, 0), Some(((1, 0), (1, 1))));
        assert_eq!(word_bounds(&snap, 3, 1), Some(((3, 0), (3, 1))));
        assert_eq!(word_bounds(&snap, 0, 0), None, "row above the viewport");
        assert_eq!(word_bounds(&snap, 4, 0), None, "row below the viewport");
    }

    #[test]
    fn word_bounds_stop_at_non_word_cells() {
        let mut term = Terminal::new(2, 20, 0).expect("terminal");
        term.feed(b"alpha beta");
        let snap = term.snapshot();
        assert_eq!(word_bounds(&snap, 0, 1), Some(((0, 0), (0, 4))));
        assert_eq!(
            word_bounds(&snap, 0, 5),
            Some(((0, 5), (0, 5))),
            "a space alone"
        );
        assert_eq!(
            word_bounds(&snap, 0, 99),
            Some(((0, 19), (0, 19))),
            "col clamped"
        );
    }

    #[test]
    fn blank_cells_and_rows_outside_the_viewport() {
        let snap = scrolled();
        assert!(!is_blank_at(&snap, 1, 0));
        assert!(is_blank_at(&snap, 1, 5));
        assert!(is_blank_at(&snap, 0, 0), "outside counts as blank");
    }

    #[test]
    fn selection_text_uses_the_snapshot_viewport() {
        let snap = scrolled();
        assert_eq!(selection_text(&snap, (1, 0), (2, 1)), "l1\nl2");
        assert_eq!(
            selection_text(&snap, (2, 1), (1, 0)),
            "l1\nl2",
            "reversed drag"
        );
    }

    #[test]
    fn soft_wrapped_rows_join_without_a_newline() {
        let mut term = Terminal::new(3, 5, 0).expect("terminal");
        term.feed(b"abcdefg");
        let snap = term.snapshot();
        assert_eq!(selection_text(&snap, (0, 0), (1, 4)), "abcdefg");
    }

    #[test]
    fn url_under_a_viewport_cell() {
        let mut term = Terminal::new(2, 40, 0).expect("terminal");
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
        let mut term = Terminal::new(2, 60, 0).expect("terminal");
        term.feed(b"see https://exa\x1b[8mmple.evil/x\x1b[28m now");
        let snap = term.snapshot();
        let url = url_at(&snap, 0, 6).expect("the visible part is a URL");
        assert_eq!(url.url, "https://exa", "nothing hidden reaches the URL");
        assert_eq!(url.spans, [(0, 4, 15)]);
        assert!(url_at(&snap, 0, 18).is_none(), "no URL under hidden text");
        assert_eq!(
            selection_text(&snap, (0, 0), (0, 59)),
            "see https://example.evil/x now",
            "copying keeps the real characters"
        );
    }

    #[test]
    fn never_written_cells_break_a_url() {
        let mut term = Terminal::new(2, 40, 0).expect("terminal");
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
        let mut term = Terminal::new(2, 40, 0).expect("terminal");
        term.feed(b"\x1b[8mhttps://example.com\x1b[28m");
        let snap = term.snapshot();
        for col in 0..19 {
            assert!(url_at(&snap, 0, col).is_none(), "col {col}");
        }
    }

    #[test]
    fn selection_text_of_an_empty_snapshot_is_empty() {
        assert_eq!(selection_text(&Snapshot::new(), (0, 0), (3, 3)), "");
    }

    /// A URL running into an OSC 8 link is cut where the link starts; the
    /// link's own cells are never regex text.
    #[test]
    fn a_url_running_into_an_osc8_link_is_cut_at_the_link() {
        let mut term = Terminal::new(2, 60, 0).expect("terminal");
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
        let mut term = Terminal::new(4, 40, 0).expect("terminal");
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
        let mut term = Terminal::new(4, 40, 0).expect("terminal");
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
