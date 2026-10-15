//! High-level terminal state machine.
//!
//! Wraps a libghostty-vt terminal handle and provides a safe, ergonomic Rust
//! interface for feeding input data, querying terminal state, and reading the
//! screen buffer.

use std::cell::Cell;

use crate::callbacks::CallbackState;
use crate::ffi;
use crate::kitty_graphics::PlacementIterator;
use crate::snapshot::RenderHandle;
use crate::VtError;

/// Default cell width in pixels (used for size report callbacks).
const DEFAULT_CELL_WIDTH: u32 = 8;
/// Default cell height in pixels (used for size report callbacks).
const DEFAULT_CELL_HEIGHT: u32 = 16;

/// Longest OSC 8 URI [`Terminal::hyperlink_at`] returns, in bytes; a longer
/// one reads as no link. libghostty stores at most 2046 bytes of URI (its OSC
/// buffer is 2048 bytes, `8;` and a NUL included), so the cap is a defence,
/// not a limit users meet.
pub const MAX_HYPERLINK_URI_BYTES: usize = 2048;

/// Events emitted by the terminal during VT parsing.
#[derive(Debug, Clone, PartialEq)]
pub enum TerminalEvent {
    /// The terminal title changed (via OSC 0 or OSC 2).
    TitleChanged(String),
    /// The terminal bell was triggered.
    Bell,
    /// A program reported its working directory (OSC 7 or OSC 9;9).
    ///
    /// Raw and untrusted (a URL, possibly remote, or a bare path); validate
    /// with `tililix_core::osc7::parse` before [`Terminal::set_pwd`].
    PwdReported(Vec<u8>),
    /// A program asked for a desktop notification (OSC 9 or OSC 777).
    ///
    /// Converted lossily from UTF-8 and otherwise raw: consumers must
    /// sanitise before display. `title` is empty for OSC 9.
    DesktopNotification { title: String, body: String },
    /// A program reported progress (OSC 9;4).
    Progress(ProgressState),
    /// A program set or cleared a clipboard (OSC 52, OSC 1337 Copy or OSC
    /// 5522). Untrusted text; libghostty was already told SUCCESS.
    ClipboardWrite(crate::clipboard::ClipboardWrite),
    /// A program waits for a clipboard's contents (OSC 52 `?`); answer it
    /// with [`crate::clipboard::ClipboardRead::answer`].
    ClipboardRead(crate::clipboard::ClipboardRead),
}

/// Progress reported through OSC 9;4; percentages are within 0..=100 and
/// `None` means the program omitted one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProgressState {
    /// Hide any progress indicator.
    Remove,
    /// Determinate progress; an omitted percentage reads as 0.
    Set(u8),
    /// The task failed.
    Error(Option<u8>),
    /// Busy, completion unknown.
    Indeterminate,
    /// The task is paused.
    Paused(Option<u8>),
}

/// A virtual terminal that processes VT escape sequences and maintains screen state.
///
/// Backed by libghostty-vt via FFI. Create with [`Terminal::new()`], feed bytes
/// with [`Terminal::feed()`], and read it through a [`Snapshot`](crate::snapshot::Snapshot).
/// `Send` (implemented in `ffi`) but not `Sync`.
///
/// # Example
///
/// ```no_run
/// use tililix_vt::Terminal;
///
/// let mut term = Terminal::new(24, 80, 10_000).expect("terminal creation");
/// term.feed(b"Hello, world!");
/// let snap = term.snapshot();
/// assert_eq!(snap.screen().cell(0, 0).c, 'H');
/// ```
pub struct Terminal {
    handle: ffi::GhosttyTerminal,
    /// Render state of the two-phase snapshot path.
    pub(crate) render: RenderHandle,
    /// A Rust-side change libghostty's dirty tracking does not see (resize,
    /// reset, viewport scroll); the next snapshot copies every row.
    pub(crate) force_full: bool,
    /// Bumped by every override change; the render side copies them when it differs.
    pub(crate) overrides_epoch: u64,
    /// Reused by every snapshot's Kitty copy; created on first use.
    pub(crate) kitty_iter: Option<PlacementIterator>,
    /// Userdata of `handle`. Fields drop after `Drop::drop` runs, so this is
    /// freed only once the handle that points at it is gone.
    pub(crate) callback_state: ffi::CallbackUserdata,
    rows: usize,
    cols: usize,
    /// Rust-side palette color overrides for all 256 indices.
    ///
    /// When set, these take precedence over the base palette from the C API
    /// when a snapshot resolves cell colours. Indices 0-15 are
    /// the base16 ANSI colors; 16-231 are the 6x6x6 color cube; 232-255 are
    /// the grayscale ramp. All 256 can be overridden by generated palettes.
    pub(crate) palette_overrides: Box<[Option<(u8, u8, u8)>; 256]>,
    /// Rust-side default foreground override, used when a cell has no explicit fg.
    pub(crate) fg_override: Option<(u8, u8, u8)>,
    /// Rust-side default background override, used when a cell has no explicit bg.
    pub(crate) bg_override: Option<(u8, u8, u8)>,
    /// Rust-side default cursor colour override; wins over the engine's cursor colour.
    pub(crate) cursor_override: Option<(u8, u8, u8)>,
    /// Configured scrollback floor in lines; the libghostty-vt limit derived
    /// from it depends on the width, so `resize` reapplies it.
    scrollback_lines: usize,
    /// Working directory set by the embedder. libghostty-vt's own pwd is not
    /// used: OSC 7 and OSC 9;9 overwrite it with raw, unvalidated URLs.
    pwd: Option<std::path::PathBuf>,
}

impl Terminal {
    /// Create a new terminal with the given dimensions and scrollback limit.
    ///
    /// At least `max_scrollback` lines of history are kept, at any width and
    /// with any content; up to one page more may be (see
    /// [`scrollback_page_margin`]). Zero disables scrollback.
    pub fn new(rows: usize, cols: usize, max_scrollback: usize) -> Result<Self, VtError> {
        let (rows16, cols16) = grid_size(rows, cols)?;
        let render = RenderHandle::new()?;
        let (max_bytes, max_lines) = scrollback_limits(max_scrollback, cols);
        let handle = ffi::terminal_new(cols16, rows16, max_bytes, max_lines)
            .map_err(|(step, rc)| VtError::InitFailed(step, rc))?;

        let callback_state = ffi::CallbackUserdata::new(CallbackState {
            events: Cell::default(),
            write_pty_buf: Cell::default(),
            cols: Cell::new(cols16),
            rows: Cell::new(rows16),
            cell_width: Cell::new(DEFAULT_CELL_WIDTH),
            cell_height: Cell::new(DEFAULT_CELL_HEIGHT),
            render: render.clone(),
            hold: std::sync::Arc::default(),
            clipboard: std::sync::Arc::default(),
            expect_empty_read: Cell::new(None),
        });
        let refused = ffi::register_callbacks(handle, &callback_state);
        if !refused.is_empty() {
            log::warn!("libghostty-vt refused the callback options {refused:?}");
        }
        if !ffi::terminal_set_clipboard_write_max_bytes(handle, crate::clipboard::WRITE_MAX_BYTES) {
            log::warn!("libghostty-vt refused the OSC 5522 write limit; it stays at 64 MiB");
        }

        let terminal = Terminal {
            handle,
            render,
            force_full: false,
            overrides_epoch: 0,
            kitty_iter: None,
            callback_state,
            rows,
            cols,
            palette_overrides: Box::new([None; 256]),
            fg_override: None,
            bg_override: None,
            cursor_override: None,
            scrollback_lines: max_scrollback,
            pwd: None,
        };
        // libghostty starts with a 0x0 px terminal; Kitty image placements
        // sized in rows/cols would then be 0 px. Sync the default cell size
        // so the pixel dimensions are never zero.
        terminal.ghostty_resize(cols16, rows16);
        Ok(terminal)
    }

    /// Pushes `cols x rows` and the current cell size to libghostty.
    ///
    /// libghostty derives its pixel dimensions (used to size Kitty image
    /// placements) from these values. With an unchanged grid this does not
    /// reflow, but it re-sends an in-band size report when mode 2048 is on.
    fn ghostty_resize(&self, cols: u16, rows: u16) {
        ffi::terminal_resize(
            self.handle,
            cols,
            rows,
            self.callback_state.cell_width.get(),
            self.callback_state.cell_height.get(),
        );
    }

    /// Feeds PTY bytes to the parser; changed rows are found through libghostty's dirty tracking at the next snapshot.
    pub fn feed(&mut self, bytes: &[u8]) {
        if bytes.is_empty() {
            return;
        }
        ffi::terminal_vt_write(self.handle, bytes);
        self.callback_state.end_feed();
    }

    /// Resize the terminal to new dimensions.
    ///
    /// When both rows and columns change simultaneously and the new row count
    /// is smaller, the resize is split into two steps (rows first, then cols)
    /// to work around a libghostty-vt bug where the cursor Y position used
    /// during reflow refers to the pre-resize active area, causing an integer
    /// underflow in the cursor-preservation logic.
    ///
    /// Sizes outside `1..=u16::MAX` are refused and leave the grid unchanged.
    pub fn resize(&mut self, rows: usize, cols: usize) -> Result<(), VtError> {
        let (rows16, cols16) = grid_size(rows, cols)?;
        let rows_shrink = rows < self.rows;
        let cols_change = cols != self.cols;

        // Reflow rebuilds the pages at the new width and prunes them against
        // the limit in force. The old width's margin is too small for a
        // narrower grid's pages, so cover both widths until the reflow is done.
        if cols_change {
            let widest_margin = scrollback_page_margin(self.cols.min(cols));
            self.apply_scrollback_limit(widest_margin);
        }

        if rows_shrink && cols_change {
            // Step 1: change rows first (keeps old cols, so no reflow).
            // This adjusts the cursor Y to fit the new row count.
            self.ghostty_resize(self.callback_state.cols.get(), rows16);
            self.callback_state.rows.set(rows16);
            self.rows = rows;
        }
        // Step 2 of a split resize, or the whole resize otherwise.
        self.ghostty_resize(cols16, rows16);
        if cols_change {
            self.apply_scrollback_limit(scrollback_page_margin(cols));
        }

        self.rows = rows;
        self.cols = cols;
        self.callback_state.cols.set(cols16);
        self.callback_state.rows.set(rows16);

        self.force_full = true;
        Ok(())
    }

    /// Sets libghostty-vt's line limit to the configured floor plus `margin`.
    /// A disabled scrollback (zero lines) has no line limit to adjust.
    fn apply_scrollback_limit(&mut self, margin: usize) {
        if self.scrollback_lines == 0 {
            return;
        }
        let max_lines = self.scrollback_lines.saturating_add(margin);
        if let Err((step, rc)) =
            ffi::terminal_set_scrollback_limits(self.handle, None, Some(max_lines))
        {
            log::warn!("{step} failed with code {rc} for a {max_lines}-line limit");
        }
    }

    /// The terminal title (set via OSC 0/2), copied out; empty when unset.
    pub fn title(&self) -> String {
        String::from_utf8_lossy(&ffi::terminal_title(self.handle)).into_owned()
    }

    /// The working directory last stored with [`Terminal::set_pwd`], if any.
    ///
    /// Independent of OSC 7 / OSC 9;9: callers validate those reports
    /// themselves and store the result here.
    pub fn pwd(&self) -> Option<std::path::PathBuf> {
        self.pwd.clone()
    }

    /// Stores (`Some`) or clears (`None` or an empty path) the working
    /// directory; it then travels with this terminal, e.g. across a pane move.
    pub fn set_pwd(&mut self, pwd: Option<&std::path::Path>) {
        self.pwd = pwd
            .filter(|p| !p.as_os_str().is_empty())
            .map(std::path::Path::to_path_buf);
    }

    /// Perform a full terminal reset (RIS).
    pub fn reset(&mut self) {
        ffi::terminal_reset(self.handle);
        self.force_full = true;
    }

    /// The raw handle, for this crate's `ffi` wrappers only.
    pub(crate) fn raw_handle(&self) -> ffi::GhosttyTerminal {
        self.handle
    }

    /// Number of rows.
    pub fn rows(&self) -> usize {
        self.rows
    }

    /// Number of columns.
    pub fn cols(&self) -> usize {
        self.cols
    }

    /// Sets the cell size in pixels for size reports (CSI 14t/16t) and
    /// libghostty's pixel dimensions, which size Kitty image placements.
    ///
    /// Call it before [`Terminal::resize`] when both change, so the resize
    /// uses the new cell size. A call with the current size is a no-op.
    pub fn set_cell_size(&mut self, width: u32, height: u32) {
        let state = &self.callback_state;
        if state.cell_width.get() == width && state.cell_height.get() == height {
            return;
        }
        state.cell_width.set(width);
        state.cell_height.set(height);
        self.ghostty_resize(state.cols.get(), state.rows.get());
    }

    /// Terminal size in pixels `(width, height)` as libghostty sees it.
    pub fn pixel_size(&self) -> (u32, u32) {
        ffi::terminal_pixel_size(self.handle)
    }

    /// Set a palette color override by index (0-255).
    ///
    /// Overrides take precedence over the VT engine's palette. Pass `None` to
    /// revert to the engine's default for that index. The next snapshot
    /// re-resolves every cell.
    pub fn set_palette_override(&mut self, index: u8, color: Option<(u8, u8, u8)>) {
        if (index as usize) < self.palette_overrides.len() {
            self.palette_overrides[index as usize] = color;
            self.overrides_epoch = self.overrides_epoch.wrapping_add(1);
        }
    }

    /// Sets the default foreground and background color overrides.
    ///
    /// When set, these override the C API's render state defaults for cells
    /// that use the default fg/bg (no explicit color). The next snapshot
    /// re-resolves every cell.
    pub fn set_default_color_overrides(
        &mut self,
        fg: Option<(u8, u8, u8)>,
        bg: Option<(u8, u8, u8)>,
    ) {
        self.fg_override = fg;
        self.bg_override = bg;
        self.overrides_epoch = self.overrides_epoch.wrapping_add(1);
    }

    /// Sets the default cursor colour override, with the same precedence as
    /// [`Self::set_default_color_overrides`]: it replaces the engine's cursor
    /// colour in the snapshot. `None` reverts to the engine's. The next
    /// snapshot re-resolves every cell.
    pub fn set_default_cursor_color_override(&mut self, cursor: Option<(u8, u8, u8)>) {
        self.cursor_override = cursor;
        self.overrides_epoch = self.overrides_epoch.wrapping_add(1);
    }

    /// Scroll the viewport by a delta (negative = up/into history, positive = down).
    pub fn scroll_viewport_delta(&mut self, delta: isize) {
        let sv = ffi::GhosttyTerminalScrollViewport {
            tag: ffi::GHOSTTY_SCROLL_VIEWPORT_DELTA,
            value: ffi::GhosttyTerminalScrollViewportValue { delta },
        };
        ffi::terminal_scroll_viewport(self.handle, sv);
        self.force_full = true;
    }

    /// Scroll the viewport to the bottom (active area).
    pub fn scroll_viewport_bottom(&mut self) {
        let sv = ffi::GhosttyTerminalScrollViewport {
            tag: ffi::GHOSTTY_SCROLL_VIEWPORT_BOTTOM,
            value: ffi::GhosttyTerminalScrollViewportValue { _padding: [0; 2] },
        };
        ffi::terminal_scroll_viewport(self.handle, sv);
        self.force_full = true;
    }

    /// Returns the number of scrollback rows currently stored.
    pub fn scrollback_rows(&self) -> usize {
        ffi::terminal_scrollback_rows(self.handle)
    }

    /// Check if focus reporting mode (DECSET 1004) is active.
    pub fn is_focus_reporting(&self) -> bool {
        ffi::terminal_mode(self.handle, ffi::GHOSTTY_MODE_FOCUS_EVENT).unwrap_or(false)
    }

    /// Check if bracketed paste mode (DECSET 2004) is active.
    pub fn is_bracketed_paste(&self) -> bool {
        ffi::terminal_mode(self.handle, ffi::GHOSTTY_MODE_BRACKETED_PASTE).unwrap_or(false)
    }

    /// Check if any mouse tracking mode is active.
    pub fn is_mouse_tracking(&self) -> bool {
        ffi::terminal_mouse_tracking(self.handle)
    }

    /// Query the scrollbar state: (total, offset, visible_len).
    pub fn scrollbar_state(&self) -> (u64, u64, u64) {
        ffi::terminal_scrollbar(self.handle)
    }

    /// Writes the OSC 8 URI of viewport cell `(row, col)` of the live screen
    /// into `buf` (cleared first, its allocation reused) and returns true;
    /// false, with `buf` empty, for a cell with no link, a cell off the
    /// viewport, a URI over [`MAX_HYPERLINK_URI_BYTES`] or one that is not
    /// UTF-8. The URI is untrusted program output. Each call resolves the cell
    /// anew: fast for viewport points, but not meant for every cell of every
    /// frame.
    pub fn hyperlink_at(&self, row: usize, col: usize, buf: &mut Vec<u8>) -> bool {
        // libghostty bounds-checks only the column of a viewport point: scrolled
        // back, a row past the viewport resolves to a real row below it.
        if row >= self.rows || col >= self.cols {
            buf.clear();
            return false;
        }
        let found = match (u16::try_from(col), u32::try_from(row)) {
            (Ok(x), Ok(y)) => {
                ffi::terminal_cell_hyperlink(self.handle, x, y, buf, MAX_HYPERLINK_URI_BYTES)
                    && std::str::from_utf8(buf).is_ok()
            }
            _ => false,
        };
        if !found {
            buf.clear();
        }
        found
    }
}

impl Drop for Terminal {
    fn drop(&mut self) {
        ffi::terminal_free(self.handle);
    }
}

// ---------------------------------------------------------------------------
// Scrollback limits
// ---------------------------------------------------------------------------

/// `(rows, cols)` as libghostty-vt's `uint16_t` grid dimensions, which must be
/// non-zero.
fn grid_size(rows: usize, cols: usize) -> Result<(u16, u16), VtError> {
    let dim = |n: usize| u16::try_from(n).ok().filter(|&n| n > 0);
    match (dim(rows), dim(cols)) {
        (Some(rows16), Some(cols16)) => Ok((rows16, cols16)),
        _ => Err(VtError::InvalidSize { rows, cols }),
    }
}

/// Upper bound on the grid bytes of one standard libghostty-vt page.
///
/// Measured at ~375 KB for every width from 1 to 1000 columns and for plain,
/// 256-colour SGR and wide/grapheme output (upstream documents "about
/// 400KB"); the bound leaves ~40% headroom for upstream layout changes.
const PAGE_GRID_BYTES_BOUND: usize = 512 * 1024;

/// Rows one page can hold at `cols`, rounded up.
///
/// libghostty-vt prunes whole pages until history is under its line limit,
/// which can leave up to a page fewer lines than the limit. Asking for this
/// many extra lines keeps the configured count as a floor.
pub(crate) fn scrollback_page_margin(cols: usize) -> usize {
    PAGE_GRID_BYTES_BOUND.div_ceil(8 + 8 * cols.max(1))
}

/// libghostty-vt `(max_bytes, max_lines)` limits that keep at least `lines`.
///
/// The byte cap is lifted (its default of 10 000 bytes would prune first),
/// except for zero lines: a zero byte cap is upstream's "no scrollback"
/// switch, whereas a zero line limit still keeps one page.
fn scrollback_limits(lines: usize, cols: usize) -> (Option<usize>, Option<usize>) {
    if lines == 0 {
        (Some(0), None)
    } else {
        (
            None,
            Some(lines.saturating_add(scrollback_page_margin(cols))),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::osc8;

    /// The URI at viewport `(row, col)`, through a fresh buffer.
    fn uri_at(t: &Terminal, row: usize, col: usize) -> Option<String> {
        let mut buf = Vec::new();
        t.hyperlink_at(row, col, &mut buf)
            .then(|| String::from_utf8(buf).expect("hyperlink_at returns UTF-8"))
    }

    /// Every linked cell gives the URI; the cell beside the link gives none
    /// and leaves the buffer empty.
    #[test]
    fn hyperlink_at_reads_the_uri_of_one_cell() {
        let mut t = Terminal::new(4, 20, 0).expect("terminal");
        t.feed(&osc8("https://a.example/x?y=1", "link"));
        assert_eq!(uri_at(&t, 0, 0).as_deref(), Some("https://a.example/x?y=1"));
        assert_eq!(uri_at(&t, 0, 3).as_deref(), Some("https://a.example/x?y=1"));
        let mut buf = b"stale".to_vec();
        assert!(!t.hyperlink_at(0, 4, &mut buf), "beside the link");
        assert!(buf.is_empty(), "a miss leaves the buffer empty");
    }

    #[test]
    fn adjacent_links_keep_their_own_uris() {
        let mut t = Terminal::new(4, 20, 0).expect("terminal");
        let mut bytes = osc8("https://a.example/", "aa");
        bytes.extend(osc8("https://b.example/", "bb"));
        t.feed(&bytes);
        assert_eq!(uri_at(&t, 0, 1).as_deref(), Some("https://a.example/"));
        assert_eq!(uri_at(&t, 0, 2).as_deref(), Some("https://b.example/"));
    }

    /// Rows are viewport rows: scrolled back, row 0 is the line in history.
    #[test]
    fn hyperlink_at_reads_the_scrolled_viewport() {
        let mut t = Terminal::new(3, 20, 100).expect("terminal");
        let mut bytes = osc8("https://old.example/", "old");
        for i in 0..5 {
            bytes.extend(format!("\r\nline {i}").bytes());
        }
        t.feed(&bytes);
        assert_eq!(uri_at(&t, 0, 0), None, "scrolled out of the viewport");
        t.scroll_viewport_delta(-3);
        assert_eq!(uri_at(&t, 0, 0).as_deref(), Some("https://old.example/"));
        assert_eq!(uri_at(&t, 1, 0), None, "the next line has no link");
    }

    /// A long URI comes back whole: the buffer grows before the read.
    #[test]
    fn a_long_uri_is_returned_whole() {
        let uri = format!("https://a.example/{}", "x".repeat(1900));
        let mut t = Terminal::new(4, 20, 0).expect("terminal");
        t.feed(&osc8(&uri, "x"));
        assert_eq!(uri_at(&t, 0, 0).as_deref(), Some(uri.as_str()));
    }

    /// Adversary: a URI that is not UTF-8 is stored by libghostty but is no
    /// link; cells off the grid and coordinates past `u16`/`u32` are none
    /// either. Every miss leaves the buffer empty.
    #[test]
    fn off_grid_cells_and_non_utf8_uris_are_no_link() {
        let mut t = Terminal::new(4, 20, 0).expect("terminal");
        t.feed(b"\x1b]8;;https://a.example/\xff\xfe\x1b\\bad\x1b]8;;\x1b\\");
        let mut buf = Vec::new();
        assert!(
            ffi::terminal_cell_hyperlink(t.raw_handle(), 0, 0, &mut buf, MAX_HYPERLINK_URI_BYTES),
            "precondition: libghostty stored the link"
        );
        assert_eq!(buf, b"https://a.example/\xff\xfe");
        for (row, col) in [(0, 0), (4, 0), (0, 20), (usize::MAX, 0), (0, usize::MAX)] {
            assert!(!t.hyperlink_at(row, col, &mut buf), "({row}, {col})");
            assert!(buf.is_empty(), "({row}, {col})");
        }
    }

    /// Adversary: scrolled back, a row past the viewport is no link even
    /// though libghostty would resolve it to a real row below the viewport.
    #[test]
    fn rows_past_a_scrolled_viewport_are_no_link() {
        let mut t = Terminal::new(3, 20, 100).expect("terminal");
        let mut bytes = Vec::new();
        for i in 0..5 {
            bytes.extend(format!("line {i}\r\n").bytes());
        }
        bytes.extend(osc8("https://below.example/", "below"));
        t.feed(&bytes);
        t.scroll_viewport_delta(-1);
        let mut buf = Vec::new();
        assert!(!t.hyperlink_at(3, 0, &mut buf), "row 3 of a 3-row viewport");
        assert!(buf.is_empty());
    }

    /// The byte cap is inclusive: a URI of exactly `max` bytes is read, one
    /// byte over is no link (libghostty cannot store one over 2048 bytes, so
    /// the cap is checked through the ffi function with a small `max`).
    #[test]
    fn the_uri_cap_is_inclusive() {
        let mut t = Terminal::new(4, 20, 0).expect("terminal");
        t.feed(&osc8("https://a.example/0123456789", "x"));
        let mut buf = Vec::new();
        assert!(ffi::terminal_cell_hyperlink(
            t.raw_handle(),
            0,
            0,
            &mut buf,
            28
        ));
        assert_eq!(buf, b"https://a.example/0123456789");
        assert!(!ffi::terminal_cell_hyperlink(
            t.raw_handle(),
            0,
            0,
            &mut buf,
            27
        ));
        assert!(buf.is_empty());
    }
}
