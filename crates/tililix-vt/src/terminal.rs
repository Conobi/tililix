//! High-level terminal state machine.
//!
//! Wraps a libghostty-vt terminal handle and provides a safe, ergonomic Rust
//! interface for feeding input data, querying terminal state, and reading the
//! screen buffer.

use std::cell::{Cell, UnsafeCell};
use std::os::raw::c_void;

use crate::callbacks::CallbackState;
use crate::ffi;
use crate::kitty_graphics::PlacementIterator;
use crate::snapshot::RenderHandle;
use crate::VtError;

/// Default cell width in pixels (used for size report callbacks).
const DEFAULT_CELL_WIDTH: u32 = 8;
/// Default cell height in pixels (used for size report callbacks).
const DEFAULT_CELL_HEIGHT: u32 = 16;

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
    /// Backing store of the `&str` that `title()` returns.
    title_buf: UnsafeCell<String>,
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

// Safety: Terminal is not Sync (UnsafeCell prevents that), but it is safe
// to send between threads because the FFI handles are exclusively owned.
unsafe impl Send for Terminal {}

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
        });
        let refused = ffi::register_callbacks(handle, &callback_state);
        if !refused.is_empty() {
            log::warn!("libghostty-vt refused the callback options {refused:?}");
        }

        let terminal = Terminal {
            handle,
            render,
            force_full: false,
            overrides_epoch: 0,
            kitty_iter: None,
            title_buf: UnsafeCell::new(String::new()),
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
        unsafe {
            ffi::ghostty_terminal_resize(
                self.handle,
                cols,
                rows,
                self.callback_state.cell_width.get(),
                self.callback_state.cell_height.get(),
            );
        }
    }

    /// Feeds PTY bytes to the parser; changed rows are found through libghostty's dirty tracking at the next snapshot.
    pub fn feed(&mut self, bytes: &[u8]) {
        if bytes.is_empty() {
            return;
        }
        unsafe {
            ffi::ghostty_terminal_vt_write(self.handle, bytes.as_ptr(), bytes.len());
        }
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

    /// Get the terminal title (set via OSC 0/2).
    pub fn title(&self) -> &str {
        let title_buf = unsafe { &mut *self.title_buf.get() };
        let mut gs = ffi::GhosttyString {
            ptr: std::ptr::null(),
            len: 0,
        };
        let rc = unsafe {
            ffi::ghostty_terminal_get(
                self.handle,
                ffi::GHOSTTY_TERMINAL_DATA_TITLE,
                &mut gs as *mut ffi::GhosttyString as *mut c_void,
            )
        };
        if rc == ffi::GHOSTTY_SUCCESS && !gs.ptr.is_null() && gs.len > 0 {
            let bytes = unsafe { std::slice::from_raw_parts(gs.ptr, gs.len) };
            *title_buf = String::from_utf8_lossy(bytes).into_owned();
        } else {
            title_buf.clear();
        }
        title_buf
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
        unsafe {
            ffi::ghostty_terminal_reset(self.handle);
        }
        self.force_full = true;
    }

    /// Get the raw terminal handle for use with other FFI calls.
    pub fn raw_handle(&self) -> ffi::GhosttyTerminal {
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
        let mut width: u32 = 0;
        let mut height: u32 = 0;
        unsafe {
            ffi::ghostty_terminal_get(
                self.handle,
                ffi::GHOSTTY_TERMINAL_DATA_WIDTH_PX,
                &mut width as *mut u32 as *mut c_void,
            );
            ffi::ghostty_terminal_get(
                self.handle,
                ffi::GHOSTTY_TERMINAL_DATA_HEIGHT_PX,
                &mut height as *mut u32 as *mut c_void,
            );
        }
        (width, height)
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
        unsafe {
            ffi::ghostty_terminal_scroll_viewport(self.handle, sv);
        }
        self.force_full = true;
    }

    /// Scroll the viewport to the bottom (active area).
    pub fn scroll_viewport_bottom(&mut self) {
        let sv = ffi::GhosttyTerminalScrollViewport {
            tag: ffi::GHOSTTY_SCROLL_VIEWPORT_BOTTOM,
            value: ffi::GhosttyTerminalScrollViewportValue { _padding: [0; 2] },
        };
        unsafe {
            ffi::ghostty_terminal_scroll_viewport(self.handle, sv);
        }
        self.force_full = true;
    }

    /// Returns the number of scrollback rows currently stored.
    pub fn scrollback_rows(&self) -> usize {
        let mut rows: usize = 0;
        unsafe {
            ffi::ghostty_terminal_get(
                self.handle,
                ffi::GHOSTTY_TERMINAL_DATA_SCROLLBACK_ROWS,
                &mut rows as *mut usize as *mut c_void,
            );
        }
        rows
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
        let mut tracking: bool = false;
        unsafe {
            ffi::ghostty_terminal_get(
                self.handle,
                ffi::GHOSTTY_TERMINAL_DATA_MOUSE_TRACKING,
                &mut tracking as *mut bool as *mut c_void,
            );
        }
        tracking
    }

    /// Query the scrollbar state: (total, offset, visible_len).
    pub fn scrollbar_state(&self) -> (u64, u64, u64) {
        let mut sb = ffi::GhosttyTerminalScrollbar {
            total: 0,
            offset: 0,
            len: 0,
        };
        unsafe {
            ffi::ghostty_terminal_get(
                self.handle,
                ffi::GHOSTTY_TERMINAL_DATA_SCROLLBAR,
                &mut sb as *mut ffi::GhosttyTerminalScrollbar as *mut c_void,
            );
        }
        (sb.total, sb.offset, sb.len)
    }
}

impl Drop for Terminal {
    fn drop(&mut self) {
        unsafe {
            ffi::ghostty_terminal_free(self.handle);
        }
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
