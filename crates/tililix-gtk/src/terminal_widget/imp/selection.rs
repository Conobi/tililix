//! Mouse selection (char, word, line; drag auto-scroll), copy to the
//! clipboard, and the URL under the pointer.

use glib::subclass::prelude::*;
use gtk4::prelude::*;
use std::cell::{Cell, RefCell};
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
    /// URL currently under the mouse cursor, if any.
    pub(in crate::terminal_widget) hovered_url: RefCell<Option<HoveredUrl>>,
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

/// State for a URL currently under the mouse cursor.
#[derive(Debug, Clone)]
pub(in crate::terminal_widget) struct HoveredUrl {
    /// Row in the visible grid.
    pub(in crate::terminal_widget) row: usize,
    /// First column of the URL (inclusive).
    pub(in crate::terminal_widget) start_col: usize,
    /// Last column of the URL (exclusive).
    pub(in crate::terminal_widget) end_col: usize,
    /// The URL string.
    pub(in crate::terminal_widget) url: String,
}

impl super::TerminalWidget {
    /// Current viewport offset in rows (0 = at bottom / no scrollback visible).
    pub(super) fn viewport_offset(&self) -> usize {
        let terminal_ref = self.terminal.borrow();
        let Some(terminal) = terminal_ref.as_ref() else {
            return 0;
        };
        let (_total, offset, _len) = terminal.scrollbar_state();
        offset as usize
    }

    /// Convert pixel coordinates to an **absolute** grid position
    /// `(absolute_row, col)` where `absolute_row = viewport_offset + viewport_row`.
    ///
    /// Returns `None` if the renderer has not yet been created.
    pub(super) fn pixel_to_grid(&self, x: f64, y: f64) -> Option<(usize, usize)> {
        let renderer_ref = self.frame.renderer.borrow();
        let renderer = renderer_ref.as_ref()?;
        let terminal_ref = self.terminal.borrow();
        let terminal = terminal_ref.as_ref()?;

        let cw = renderer.cell_width();
        let ch = renderer.cell_height();
        if cw <= 0.0 || ch <= 0.0 {
            return None;
        }

        let max_row = terminal.rows().saturating_sub(1);
        let max_col = terminal.cols().saturating_sub(1);

        let col = (x / cw).max(0.0) as usize;
        let viewport_row = (y / ch).max(0.0) as usize;
        let (_total, offset, _len) = terminal.scrollbar_state();
        let abs_row = offset as usize + viewport_row.min(max_row);

        Some((abs_row, col.min(max_col)))
    }
    /// Return the word boundaries at an **absolute** `(row, col)` position.
    ///
    /// Converts to viewport-relative internally. Returns absolute positions.
    /// Returns `None` if the terminal or screen is unavailable.
    fn word_bounds_at(&self, abs_row: usize, col: usize) -> Option<SelectionRange> {
        let terminal_ref = self.terminal.borrow();
        let terminal = terminal_ref.as_ref()?;
        let screen = terminal.screen();
        let vp = {
            let (_total, offset, _len) = terminal.scrollbar_state();
            offset as usize
        };
        let vp_row = abs_row.saturating_sub(vp);
        if vp_row >= screen.rows() {
            return None;
        }
        let cells = screen.row(vp_row);
        let num_cols = cells.len();
        let col = col.min(num_cols.saturating_sub(1));

        let char_at = |c: usize| -> char { cells[c].c };

        if !is_word_char(char_at(col)) {
            return Some(((abs_row, col), (abs_row, col)));
        }

        let mut start_col = col;
        while start_col > 0 && is_word_char(char_at(start_col - 1)) {
            start_col -= 1;
        }
        let mut end_col = col;
        while end_col + 1 < num_cols && is_word_char(char_at(end_col + 1)) {
            end_col += 1;
        }

        Some(((abs_row, start_col), (abs_row, end_col)))
    }

    /// Select the word at the given grid position.
    ///
    /// If the cell is empty or whitespace, selects the entire line
    /// instead (matching Tilix/VTE behavior).
    fn select_word(&self, abs_row: usize, col: usize) {
        let vp = self.viewport_offset();
        let vp_row = abs_row.saturating_sub(vp);
        let is_empty = self
            .terminal
            .borrow()
            .as_ref()
            .and_then(|t| {
                let cells = t.screen().row(vp_row);
                cells.get(col).map(|cell| cell.c == '\0' || cell.c == ' ')
            })
            .unwrap_or(true);

        if is_empty {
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

    /// Select the entire line at the given row.
    ///
    /// Stores the anchor for drag extension (triple-click-drag selects
    /// line-by-line).
    fn select_line(&self, abs_row: usize) {
        let terminal_ref = self.terminal.borrow();
        let Some(terminal) = terminal_ref.as_ref() else {
            return;
        };
        let screen = terminal.screen();
        let last_col = screen.cols().saturating_sub(1);
        let start = (abs_row, 0);
        let end = (abs_row, last_col);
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
            let terminal_ref = self.terminal.borrow();
            let Some(terminal) = terminal_ref.as_ref() else {
                return;
            };
            let last_col = terminal.screen().cols().saturating_sub(1);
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
    pub(crate) fn begin_selection(&self, pos: (usize, usize), n_press: i32, shift: bool) {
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

            let (cols, rows, vp) = {
                let mut terminal_ref = imp.terminal.borrow_mut();
                let Some(terminal) = terminal_ref.as_mut() else {
                    return glib::ControlFlow::Break;
                };
                terminal.scroll_viewport_delta(scroll_amount);
                let cols = terminal.cols();
                let rows = terminal.rows();
                let (_total, offset, _len) = terminal.scrollbar_state();
                (cols, rows, offset as usize)
            };

            imp.sync_adjustment_from_terminal();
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
    /// Copy the currently selected text to the system clipboard.
    ///
    /// Extracts text from the terminal screen across the selection range,
    /// using `is_row_wrapped` to decide whether to insert newlines between
    /// rows. The selection is kept, as in Ghostty's default
    /// (`selection-clear-on-copy = false`).
    pub(crate) fn copy_selection_to_clipboard(
        &self,
        widget: &crate::terminal_widget::TerminalWidget,
    ) {
        let text = {
            let start = self.sel.selection_start.borrow();
            let end = self.sel.selection_end.borrow();
            let (Some(s), Some(e)) = (*start, *end) else {
                return;
            };

            // Normalize so start <= end (reading order).
            let (abs_start_row, start_col, abs_end_row, end_col) = if s <= e {
                (s.0, s.1, e.0, e.1)
            } else {
                (e.0, e.1, s.0, s.1)
            };

            let terminal_ref = self.terminal.borrow();
            let Some(terminal) = terminal_ref.as_ref() else {
                return;
            };
            let screen = terminal.screen();

            // Convert absolute rows to viewport-relative for screen access.
            let vp = self.viewport_offset();
            let num_rows = screen.rows();
            let num_cols = screen.cols();
            let start_row = abs_start_row
                .saturating_sub(vp)
                .min(num_rows.saturating_sub(1));
            let end_row = abs_end_row
                .saturating_sub(vp)
                .min(num_rows.saturating_sub(1));
            let start_col = start_col.min(num_cols.saturating_sub(1));
            let end_col = end_col.min(num_cols.saturating_sub(1));

            let mut result = String::new();
            for row in start_row..=end_row {
                let (col_begin, col_end) = if start_row == end_row {
                    (start_col, end_col)
                } else if row == start_row {
                    (start_col, num_cols.saturating_sub(1))
                } else if row == end_row {
                    (0, end_col)
                } else {
                    (0, num_cols.saturating_sub(1))
                };

                for col in col_begin..=col_end {
                    screen.cell(row, col).write_grapheme(&mut result);
                }

                // Trim trailing whitespace from the row.
                let trimmed = result.trim_end().len();
                result.truncate(trimmed);

                // Insert newline between rows unless the row is soft-wrapped.
                if row < end_row && !screen.is_row_wrapped(row) {
                    result.push('\n');
                }
            }

            result
        };

        if !text.is_empty() {
            widget.clipboard().set_text(&text);
            log::debug!("copied {} bytes to clipboard", text.len());
        }
    }
}

/// Extract the text content of a single screen row, along with
/// cumulative byte offsets for URL column mapping.
///
/// Returns `(text, byte_offsets)` where `byte_offsets[col]` is the
/// byte offset in `text` where column `col` starts.
fn extract_row_text_with_offsets(screen: &Screen, row: usize) -> (String, Vec<usize>) {
    let cells = screen.row(row);
    let mut text = String::with_capacity(cells.len());
    let mut offsets = Vec::with_capacity(cells.len() + 1);
    for cell in cells {
        offsets.push(text.len());
        cell.write_grapheme(&mut text);
    }
    offsets.push(text.len());
    let trimmed_len = text.trim_end().len();
    text.truncate(trimmed_len);
    (text, offsets)
}

impl super::TerminalWidget {
    /// Update the hovered URL state based on the current mouse position.
    ///
    /// Converts pixel coordinates to grid coordinates, extracts the row
    /// text, runs URL detection, and checks whether the cursor column
    /// falls within any detected URL. Updates the `hovered_url` field
    /// and the mouse cursor accordingly.
    pub(super) fn update_hovered_url(&self, x: f64, y: f64) {
        // Read cell dimensions from the renderer.
        let cell_dims = {
            let renderer_ref = self.frame.renderer.borrow();
            renderer_ref
                .as_ref()
                .map(|r| (r.cell_width(), r.cell_height()))
        };
        let Some((cw, ch)) = cell_dims else {
            return;
        };
        if cw <= 0.0 || ch <= 0.0 {
            return;
        }

        let grid_row = (y / ch) as usize;
        let grid_col = (x / cw) as usize;

        // Extract the row text and detect URLs.
        let found_url = {
            let terminal_ref = self.terminal.borrow();
            let Some(terminal) = terminal_ref.as_ref() else {
                return;
            };
            let screen = terminal.screen();
            if grid_row >= screen.rows() {
                None
            } else {
                let (row_text, offsets) = extract_row_text_with_offsets(screen, grid_row);
                let urls = url_detector::detect_urls(&row_text);

                urls.into_iter().find_map(|url_match| {
                    let start_col = byte_offset_to_col(&offsets, url_match.start);
                    let end_col = byte_offset_to_col(&offsets, url_match.end);
                    if grid_col >= start_col && grid_col < end_col {
                        Some(HoveredUrl {
                            row: grid_row,
                            start_col,
                            end_col,
                            url: url_match.url,
                        })
                    } else {
                        None
                    }
                })
            }
        };

        // Update state and cursor, requesting a redraw only when changed.
        let changed = {
            let mut hovered = self.sel.hovered_url.borrow_mut();
            let previously_hovered = hovered.is_some();
            let now_hovered = found_url.is_some();
            *hovered = found_url;
            previously_hovered || now_hovered
        };

        // Set cursor on the DrawingArea (not the parent widget) because
        // GTK4 uses the deepest widget's cursor when the pointer is
        // over it — a cursor set on the parent would be shadowed.
        let da_ref = self.drawing_area.borrow();
        if let Some(da) = da_ref.as_ref() {
            if self.sel.hovered_url.borrow().is_some() {
                da.set_cursor_from_name(Some("pointer"));
            } else {
                let is_tracking = self
                    .terminal
                    .borrow()
                    .as_ref()
                    .is_some_and(|t| t.is_mouse_tracking());
                if is_tracking {
                    da.set_cursor_from_name(Some("default"));
                } else {
                    da.set_cursor_from_name(Some("text"));
                }
            }
        }

        if changed {
            let da_ref = self.drawing_area.borrow();
            if let Some(da) = da_ref.as_ref() {
                da.queue_draw();
            }
        }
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
