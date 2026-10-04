//! High-level terminal state machine.
//!
//! Wraps a libghostty-vt terminal handle and provides a safe, ergonomic Rust
//! interface for feeding input data, querying terminal state, and reading the
//! screen buffer.

use std::cell::UnsafeCell;
use std::os::raw::c_void;

use unicode_width::UnicodeWidthChar;

use crate::cell::{CellAttributes, CellFlags, Color};
use crate::ffi;
use crate::screen::Screen;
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

/// Per-terminal userdata carried through C callbacks.
pub(crate) struct CallbackState {
    /// Pending events from callbacks.
    events: Vec<TerminalEvent>,
    /// Accumulator for write-PTY data.
    write_pty_buf: Vec<Vec<u8>>,
    /// Terminal dimensions for the SIZE callback.
    cols: u16,
    rows: u16,
    cell_width: u32,
    cell_height: u32,
}

impl CallbackState {
    /// Queues an OSC 9/777 notification, minus ConEmu residue.
    pub(crate) fn on_desktop_notification(&mut self, title: &[u8], body: &[u8]) {
        if let Some(event) = desktop_notification_event(title, body) {
            self.events.push(event);
        }
    }

    /// Queues an OSC 9;4 report; unknown states are dropped.
    pub(crate) fn on_progress_report(&mut self, state: i32, progress: i8) {
        if let Some(progress) = progress_state(state, progress) {
            self.events.push(TerminalEvent::Progress(progress));
        }
    }
}

/// The event for a notification request, or `None` for ConEmu residue.
///
/// libghostty-vt turns an OSC 9 payload it cannot parse as ConEmu (`9;1`,
/// `9;4;7`, `9;42;x`) into a notification body. foot's rule drops those:
/// empty title and a body of ASCII digits followed by `;` or the end. The
/// accepted cost is that an all-digit OSC 9 notification is lost.
fn desktop_notification_event(title: &[u8], body: &[u8]) -> Option<TerminalEvent> {
    if title.is_empty() && is_conemu_residue(body) {
        return None;
    }
    Some(TerminalEvent::DesktopNotification {
        title: String::from_utf8_lossy(title).into_owned(),
        body: String::from_utf8_lossy(body).into_owned(),
    })
}

/// Whether `body` matches `^[0-9]+(;|$)`.
fn is_conemu_residue(body: &[u8]) -> bool {
    let digits = body.iter().take_while(|b| b.is_ascii_digit()).count();
    digits > 0 && matches!(body.get(digits), None | Some(b';'))
}

/// Maps a C progress report (`progress` is -1 when omitted) to
/// [`ProgressState`], clamping to 0..=100 even though upstream already does.
fn progress_state(state: i32, progress: i8) -> Option<ProgressState> {
    let percent = u8::try_from(progress).ok().map(|p| p.min(100));
    Some(match state {
        ffi::GHOSTTY_TERMINAL_PROGRESS_STATE_REMOVE => ProgressState::Remove,
        ffi::GHOSTTY_TERMINAL_PROGRESS_STATE_SET => ProgressState::Set(percent.unwrap_or(0)),
        ffi::GHOSTTY_TERMINAL_PROGRESS_STATE_ERROR => ProgressState::Error(percent),
        ffi::GHOSTTY_TERMINAL_PROGRESS_STATE_INDETERMINATE => ProgressState::Indeterminate,
        ffi::GHOSTTY_TERMINAL_PROGRESS_STATE_PAUSE => ProgressState::Paused(percent),
        _ => return None,
    })
}

/// Interior-mutable cache for screen state.
struct Cache {
    screen: Screen,
    title_buf: String,
    screen_dirty: bool,
}

/// A virtual terminal that processes VT escape sequences and maintains screen state.
///
/// Backed by libghostty-vt via FFI. Create with [`Terminal::new()`], feed bytes
/// with [`Terminal::feed()`], and read the screen with [`Terminal::screen()`].
///
/// # Example
///
/// ```no_run
/// use tililix_vt::Terminal;
///
/// let mut term = Terminal::new(24, 80, 10_000).expect("terminal creation");
/// term.feed(b"Hello, world!");
/// let screen = term.screen();
/// assert_eq!(screen.cell(0, 0).c, 'H');
/// ```
pub struct Terminal {
    handle: ffi::GhosttyTerminal,
    render_state: ffi::GhosttyRenderState,
    row_iter: ffi::GhosttyRenderStateRowIterator,
    row_cells: ffi::GhosttyRenderStateRowCells,
    cache: UnsafeCell<Cache>,
    callback_state: Box<CallbackState>,
    rows: usize,
    cols: usize,
    /// Rust-side palette color overrides for all 256 indices.
    ///
    /// When set, these take precedence over the base palette from the C API
    /// during color resolution in [`resolve_style_color`]. Indices 0-15 are
    /// the base16 ANSI colors; 16-231 are the 6x6x6 color cube; 232-255 are
    /// the grayscale ramp. All 256 can be overridden by generated palettes.
    palette_overrides: Box<[Option<(u8, u8, u8)>; 256]>,
    /// Rust-side default foreground override, used when a cell has no explicit fg.
    fg_override: Option<(u8, u8, u8)>,
    /// Rust-side default background override, used when a cell has no explicit bg.
    bg_override: Option<(u8, u8, u8)>,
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
        let (max_bytes, max_lines) = scrollback_limits(max_scrollback, cols);
        let handle = ffi::terminal_new(cols16, rows16, max_bytes, max_lines)
            .map_err(|(step, rc)| VtError::InitFailed(step, rc))?;

        let mut render_state: ffi::GhosttyRenderState = std::ptr::null_mut();
        let rc = unsafe { ffi::ghostty_render_state_new(std::ptr::null(), &mut render_state) };
        if rc != ffi::GHOSTTY_SUCCESS {
            unsafe { ffi::ghostty_terminal_free(handle) };
            return Err(VtError::InitFailed("ghostty_render_state_new", rc));
        }

        let mut row_iter: ffi::GhosttyRenderStateRowIterator = std::ptr::null_mut();
        let rc =
            unsafe { ffi::ghostty_render_state_row_iterator_new(std::ptr::null(), &mut row_iter) };
        if rc != ffi::GHOSTTY_SUCCESS {
            unsafe {
                ffi::ghostty_render_state_free(render_state);
                ffi::ghostty_terminal_free(handle);
            }
            return Err(VtError::InitFailed("row_iterator_new", rc));
        }

        let mut row_cells: ffi::GhosttyRenderStateRowCells = std::ptr::null_mut();
        let rc =
            unsafe { ffi::ghostty_render_state_row_cells_new(std::ptr::null(), &mut row_cells) };
        if rc != ffi::GHOSTTY_SUCCESS {
            unsafe {
                ffi::ghostty_render_state_row_iterator_free(row_iter);
                ffi::ghostty_render_state_free(render_state);
                ffi::ghostty_terminal_free(handle);
            }
            return Err(VtError::InitFailed("row_cells_new", rc));
        }

        let callback_state = Box::new(CallbackState {
            events: Vec::new(),
            write_pty_buf: Vec::new(),
            cols: cols16,
            rows: rows16,
            cell_width: DEFAULT_CELL_WIDTH,
            cell_height: DEFAULT_CELL_HEIGHT,
        });

        // Register userdata.
        let userdata_ptr = &*callback_state as *const CallbackState as *const c_void;
        unsafe {
            ffi::ghostty_terminal_set(handle, ffi::GHOSTTY_TERMINAL_OPT_USERDATA, userdata_ptr);
        }

        // Register callbacks.
        unsafe {
            ffi::ghostty_terminal_set(
                handle,
                ffi::GHOSTTY_TERMINAL_OPT_WRITE_PTY,
                write_pty_callback as *const c_void,
            );
            ffi::ghostty_terminal_set(
                handle,
                ffi::GHOSTTY_TERMINAL_OPT_SIZE,
                size_callback as *const c_void,
            );
            ffi::ghostty_terminal_set(
                handle,
                ffi::GHOSTTY_TERMINAL_OPT_DEVICE_ATTRIBUTES,
                device_attributes_callback as *const c_void,
            );
            ffi::ghostty_terminal_set(
                handle,
                ffi::GHOSTTY_TERMINAL_OPT_XTVERSION,
                xtversion_callback as *const c_void,
            );
            ffi::ghostty_terminal_set(
                handle,
                ffi::GHOSTTY_TERMINAL_OPT_TITLE_CHANGED,
                title_changed_callback as *const c_void,
            );
            ffi::ghostty_terminal_set(
                handle,
                ffi::GHOSTTY_TERMINAL_OPT_BELL,
                bell_callback as *const c_void,
            );
        }
        if !ffi::register_attention_callbacks(handle) {
            log::warn!("libghostty-vt refused the notification/progress callbacks");
        }

        let terminal = Terminal {
            handle,
            render_state,
            row_iter,
            row_cells,
            cache: UnsafeCell::new(Cache {
                screen: Screen::new(rows, cols),
                title_buf: String::new(),
                screen_dirty: true,
            }),
            callback_state,
            rows,
            cols,
            palette_overrides: Box::new([None; 256]),
            fg_override: None,
            bg_override: None,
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
                self.callback_state.cell_width,
                self.callback_state.cell_height,
            );
        }
    }

    /// Feed raw bytes from the PTY into the terminal parser.
    ///
    /// Updates terminal state according to VT escape sequences in the data.
    pub fn feed(&mut self, bytes: &[u8]) {
        if bytes.is_empty() {
            return;
        }
        unsafe {
            ffi::ghostty_terminal_vt_write(self.handle, bytes.as_ptr(), bytes.len());
        }
        let cache = self.cache.get_mut();
        cache.screen_dirty = true;
    }

    /// Get the current screen state.
    ///
    /// Synchronizes the render state from the terminal and rebuilds the
    /// cached cell grid if anything has changed.
    pub fn screen(&self) -> &Screen {
        // Safety: Terminal is !Sync so no concurrent access is possible.
        let cache = unsafe { &mut *self.cache.get() };
        self.sync_screen(cache);
        cache.screen_dirty = false;
        &cache.screen
    }

    /// Get the cursor position as `(row, col)` in viewport coordinates.
    ///
    /// Returns `None` when the cursor is not present in the current viewport —
    /// for example when the user has scrolled up into the scrollback history so
    /// far that the active cursor row is below the visible area. Callers must
    /// treat `None` as "do not draw a cursor" rather than substituting a
    /// position, since the underlying libghostty viewport cursor genuinely has
    /// no value in that state.
    pub fn cursor(&self) -> Option<(usize, usize)> {
        // Ensure render state is up-to-date.
        let _ = self.screen();

        let mut has_value: bool = false;
        unsafe {
            ffi::ghostty_render_state_get(
                self.render_state,
                ffi::GHOSTTY_RENDER_STATE_DATA_CURSOR_VIEWPORT_HAS_VALUE,
                &mut has_value as *mut bool as *mut c_void,
            );
        }
        if !has_value {
            return None;
        }

        let mut x: u16 = 0;
        let mut y: u16 = 0;
        unsafe {
            ffi::ghostty_render_state_get(
                self.render_state,
                ffi::GHOSTTY_RENDER_STATE_DATA_CURSOR_VIEWPORT_Y,
                &mut y as *mut u16 as *mut c_void,
            );
            ffi::ghostty_render_state_get(
                self.render_state,
                ffi::GHOSTTY_RENDER_STATE_DATA_CURSOR_VIEWPORT_X,
                &mut x as *mut u16 as *mut c_void,
            );
        }
        Some((y as usize, x as usize))
    }

    /// Is the cursor visible?
    pub fn cursor_visible(&self) -> bool {
        let mut visible: bool = true;
        unsafe {
            ffi::ghostty_render_state_get(
                self.render_state,
                ffi::GHOSTTY_RENDER_STATE_DATA_CURSOR_VISIBLE,
                &mut visible as *mut bool as *mut c_void,
            );
        }
        visible
    }

    /// Get the cursor visual style (set via DECSCUSR).
    ///
    /// Returns the raw style integer from libghostty-vt:
    /// 0 = bar, 1 = block, 2 = underline, 3 = block hollow.
    pub fn cursor_style_raw(&self) -> i32 {
        let mut style: i32 = ffi::GHOSTTY_CURSOR_STYLE_BLOCK;
        unsafe {
            ffi::ghostty_render_state_get(
                self.render_state,
                ffi::GHOSTTY_RENDER_STATE_DATA_CURSOR_VISUAL_STYLE,
                &mut style as *mut i32 as *mut c_void,
            );
        }
        style
    }

    /// Whether the cursor should blink (set via DECSCUSR).
    pub fn cursor_blinking(&self) -> bool {
        let mut blinking: bool = false;
        unsafe {
            ffi::ghostty_render_state_get(
                self.render_state,
                ffi::GHOSTTY_RENDER_STATE_DATA_CURSOR_BLINKING,
                &mut blinking as *mut bool as *mut c_void,
            );
        }
        blinking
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
            self.ghostty_resize(self.callback_state.cols, rows16);
            self.callback_state.rows = rows16;
            self.rows = rows;
        }
        // Step 2 of a split resize, or the whole resize otherwise.
        self.ghostty_resize(cols16, rows16);
        if cols_change {
            self.apply_scrollback_limit(scrollback_page_margin(cols));
        }

        self.rows = rows;
        self.cols = cols;
        self.callback_state.cols = cols16;
        self.callback_state.rows = rows16;

        let cache = self.cache.get_mut();
        cache.screen.resize(rows, cols);
        cache.screen_dirty = true;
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
        let cache = unsafe { &mut *self.cache.get() };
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
            cache.title_buf = String::from_utf8_lossy(bytes).into_owned();
        } else {
            cache.title_buf.clear();
        }
        &cache.title_buf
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
        let cache = self.cache.get_mut();
        cache.screen_dirty = true;
    }

    /// Drain pending events (title changes, bell, etc.).
    pub fn drain_events(&mut self) -> Vec<TerminalEvent> {
        std::mem::take(&mut self.callback_state.events)
    }

    /// Drain accumulated write-PTY data (DA responses, etc.).
    pub fn drain_write_pty(&mut self) -> Vec<Vec<u8>> {
        std::mem::take(&mut self.callback_state.write_pty_buf)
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
        if self.callback_state.cell_width == width && self.callback_state.cell_height == height {
            return;
        }
        self.callback_state.cell_width = width;
        self.callback_state.cell_height = height;
        self.ghostty_resize(self.callback_state.cols, self.callback_state.rows);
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
    /// Overrides are applied in [`resolve_style_color`] before reading the
    /// base palette from the C API. Pass `None` to revert to the VT engine's
    /// default for that index. Marks the screen cache dirty so all cells
    /// re-resolve their colors on the next render.
    pub fn set_palette_override(&mut self, index: u8, color: Option<(u8, u8, u8)>) {
        if (index as usize) < self.palette_overrides.len() {
            self.palette_overrides[index as usize] = color;
            let cache = self.cache.get_mut();
            cache.screen_dirty = true;
        }
    }

    /// Sets the default foreground and background color overrides.
    ///
    /// When set, these override the C API's render state defaults for cells
    /// that use the default fg/bg (no explicit color). Marks the screen
    /// dirty so existing cells re-resolve on the next render.
    pub fn set_default_color_overrides(
        &mut self,
        fg: Option<(u8, u8, u8)>,
        bg: Option<(u8, u8, u8)>,
    ) {
        self.fg_override = fg;
        self.bg_override = bg;
        let cache = self.cache.get_mut();
        cache.screen_dirty = true;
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
        let cache = self.cache.get_mut();
        cache.screen_dirty = true;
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
        let cache = self.cache.get_mut();
        cache.screen_dirty = true;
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

    // -----------------------------------------------------------------------
    // Private: screen synchronization
    // -----------------------------------------------------------------------

    /// Resolve a `GhosttyStyleColor` to a concrete RGB value.
    fn resolve_style_color(
        &self,
        color: ffi::GhosttyStyleColor,
        default_rgb: ffi::GhosttyColorRgb,
        palette: &[ffi::GhosttyColorRgb; 256],
    ) -> ffi::GhosttyColorRgb {
        match color.tag {
            ffi::GhosttyStyleColorTag::None => default_rgb,
            ffi::GhosttyStyleColorTag::Rgb => unsafe { color.value.rgb },
            ffi::GhosttyStyleColorTag::Palette => {
                let index = unsafe { color.value.palette } as usize;
                // Check Rust-side override before C API palette.
                if index < self.palette_overrides.len() {
                    if let Some((r, g, b)) = self.palette_overrides[index] {
                        return ffi::GhosttyColorRgb { r, g, b };
                    }
                }
                if index < 256 {
                    palette[index]
                } else {
                    default_rgb
                }
            }
        }
    }

    /// Synchronize the cached Screen from the libghostty-vt render state.
    fn sync_screen(&self, cache: &mut Cache) {
        let rc = unsafe { ffi::ghostty_render_state_update(self.render_state, self.handle) };
        if rc != ffi::GHOSTTY_SUCCESS {
            return;
        }

        let mut dirty: i32 = ffi::GHOSTTY_RENDER_STATE_DIRTY_FALSE;
        unsafe {
            ffi::ghostty_render_state_get(
                self.render_state,
                ffi::GHOSTTY_RENDER_STATE_DATA_DIRTY,
                &mut dirty as *mut i32 as *mut c_void,
            );
        }

        let first_sync = cache.screen.generation() == 0;
        if dirty == ffi::GHOSTTY_RENDER_STATE_DIRTY_FALSE && !first_sync && !cache.screen_dirty {
            return;
        }

        // Get colors from render state, then apply Rust-side overrides.
        let mut colors = ffi::GhosttyRenderStateColors::init_sized();
        if !ffi::render_state_colors(self.render_state, &mut colors) {
            return;
        }
        if let Some((r, g, b)) = self.fg_override {
            colors.foreground = ffi::GhosttyColorRgb { r, g, b };
        }
        if let Some((r, g, b)) = self.bg_override {
            colors.background = ffi::GhosttyColorRgb { r, g, b };
        }

        // Get dimensions.
        let mut rs_cols: u16 = 0;
        let mut rs_rows: u16 = 0;
        unsafe {
            ffi::ghostty_render_state_get(
                self.render_state,
                ffi::GHOSTTY_RENDER_STATE_DATA_COLS,
                &mut rs_cols as *mut u16 as *mut c_void,
            );
            ffi::ghostty_render_state_get(
                self.render_state,
                ffi::GHOSTTY_RENDER_STATE_DATA_ROWS,
                &mut rs_rows as *mut u16 as *mut c_void,
            );
        }

        let num_rows = rs_rows as usize;
        let num_cols = rs_cols as usize;
        cache.screen.ensure_capacity(num_rows, num_cols);

        // Populate the row iterator.
        let mut row_iter = self.row_iter;
        unsafe {
            ffi::ghostty_render_state_get(
                self.render_state,
                ffi::GHOSTTY_RENDER_STATE_DATA_ROW_ITERATOR,
                &mut row_iter as *mut ffi::GhosttyRenderStateRowIterator as *mut c_void,
            );
        }

        let mut row_idx: usize = 0;
        let mut grapheme_buf: Vec<char> = Vec::with_capacity(16);
        let mut codepoints_buf: Vec<u32> = Vec::with_capacity(16);

        while unsafe { ffi::ghostty_render_state_row_iterator_next(self.row_iter) } {
            if row_idx >= num_rows {
                break;
            }

            // Get cells for this row.
            let mut row_cells = self.row_cells;
            unsafe {
                ffi::ghostty_render_state_row_get(
                    self.row_iter,
                    ffi::GHOSTTY_RENDER_STATE_ROW_DATA_CELLS,
                    &mut row_cells as *mut ffi::GhosttyRenderStateRowCells as *mut c_void,
                );
            }

            // Skip clean rows — their Screen data is still valid.
            // Must bypass cell loop, padding loop, wrap-flag extraction,
            // AND dirty-flag clear. The dirty flag is already false for
            // skipped rows, so no clearing is needed.
            if !cache.screen_dirty && cache.screen.generation() > 0 {
                let mut row_dirty: bool = true;
                let dirty_rc = unsafe {
                    ffi::ghostty_render_state_row_get(
                        self.row_iter,
                        ffi::GHOSTTY_RENDER_STATE_ROW_DATA_DIRTY,
                        &mut row_dirty as *mut bool as *mut c_void,
                    )
                };
                if dirty_rc == ffi::GHOSTTY_SUCCESS && !row_dirty {
                    row_idx += 1;
                    continue;
                }
            }

            let mut col_idx: usize = 0;

            while unsafe { ffi::ghostty_render_state_row_cells_next(self.row_cells) } {
                if col_idx >= num_cols {
                    break;
                }

                // Get grapheme length.
                let mut grapheme_len: u32 = 0;
                unsafe {
                    ffi::ghostty_render_state_row_cells_get(
                        self.row_cells,
                        ffi::GHOSTTY_RENDER_STATE_ROW_CELLS_DATA_GRAPHEMES_LEN,
                        &mut grapheme_len as *mut u32 as *mut c_void,
                    );
                }

                // Detect wide character via C API raw cell.
                let mut cell_flags = CellFlags::empty();
                let mut raw_cell: ffi::GhosttyCell = 0;
                let raw_ok = unsafe {
                    ffi::ghostty_render_state_row_cells_get(
                        self.row_cells,
                        ffi::GHOSTTY_RENDER_STATE_ROW_CELLS_DATA_RAW,
                        &mut raw_cell as *mut ffi::GhosttyCell as *mut c_void,
                    )
                };
                if raw_ok == ffi::GHOSTTY_SUCCESS && raw_cell != 0 {
                    let mut wide_value: i32 = 0;
                    let wide_ok = unsafe {
                        ffi::ghostty_cell_get(
                            raw_cell,
                            ffi::GHOSTTY_CELL_DATA_WIDE,
                            &mut wide_value as *mut i32 as *mut c_void,
                        )
                    };
                    if wide_ok == ffi::GHOSTTY_SUCCESS {
                        match wide_value {
                            ffi::GHOSTTY_CELL_WIDE_WIDE => {
                                cell_flags = cell_flags | CellFlags::WIDE_CHAR;
                            }
                            ffi::GHOSTTY_CELL_WIDE_SPACER_TAIL
                            | ffi::GHOSTTY_CELL_WIDE_SPACER_HEAD => {
                                cell_flags = cell_flags | CellFlags::WIDE_CHAR_SPACER;
                            }
                            _ => {} // NARROW or unknown
                        }
                    }
                }

                if grapheme_len == 0 {
                    // Empty cell: resolve background color from style.
                    let mut style = ffi::GhosttyStyle::init_sized();
                    unsafe {
                        ffi::ghostty_render_state_row_cells_get(
                            self.row_cells,
                            ffi::GHOSTTY_RENDER_STATE_ROW_CELLS_DATA_STYLE,
                            &mut style as *mut ffi::GhosttyStyle as *mut c_void,
                        );
                    }

                    let bg = if style.inverse {
                        let resolved = self.resolve_style_color(
                            style.fg_color,
                            colors.foreground,
                            &colors.palette,
                        );
                        Color::Rgb(resolved.r, resolved.g, resolved.b)
                    } else if style.bg_color.tag != ffi::GhosttyStyleColorTag::None {
                        let resolved = self.resolve_style_color(
                            style.bg_color,
                            colors.background,
                            &colors.palette,
                        );
                        Color::Rgb(resolved.r, resolved.g, resolved.b)
                    } else {
                        Color::Default
                    };

                    let spacer_char = if cell_flags.contains(CellFlags::WIDE_CHAR_SPACER) {
                        '\0'
                    } else {
                        ' '
                    };
                    let attrs = CellAttributes {
                        bg,
                        ..CellAttributes::default()
                    };
                    cache.screen.update_cell(
                        row_idx,
                        col_idx,
                        spacer_char,
                        cell_flags,
                        attrs,
                        None,
                    );
                    col_idx += 1;
                    continue;
                }

                // Get grapheme codepoints. The buffer must be at least
                // `grapheme_len` elements — the C API writes unconditionally
                // with no bounds check.
                let len = grapheme_len as usize;
                codepoints_buf.clear();
                codepoints_buf.resize(len, 0);
                unsafe {
                    ffi::ghostty_render_state_row_cells_get(
                        self.row_cells,
                        ffi::GHOSTTY_RENDER_STATE_ROW_CELLS_DATA_GRAPHEMES_BUF,
                        codepoints_buf.as_mut_ptr() as *mut c_void,
                    );
                }

                // Build the cell's char + extra from codepoints.
                let (primary_char, extra): (char, Option<std::sync::Arc<Vec<char>>>) = if len == 1 {
                    // ASCII fast-path: skip char::from_u32 for ASCII.
                    let cp = codepoints_buf[0];
                    let ch = if cp < 128 {
                        cp as u8 as char
                    } else {
                        char::from_u32(cp).unwrap_or(' ')
                    };
                    (ch, None)
                } else {
                    // Multi-codepoint grapheme.
                    grapheme_buf.clear();
                    for &cp in &codepoints_buf {
                        if let Some(ch) = char::from_u32(cp) {
                            grapheme_buf.push(ch);
                        }
                    }
                    if grapheme_buf.is_empty() {
                        (' ', None)
                    } else if grapheme_buf.len() == 1 {
                        (grapheme_buf[0], None)
                    } else {
                        let first = grapheme_buf[0];
                        let arc = std::sync::Arc::new(grapheme_buf.clone());
                        cell_flags = cell_flags | CellFlags::HAS_EXTRA;
                        (first, Some(arc))
                    }
                };

                // Apply unicode-width fallback for wide-char detection when
                // the C API didn't report it (e.g. raw_cell was 0).
                if !cell_flags.contains(CellFlags::WIDE_CHAR)
                    && !cell_flags.contains(CellFlags::WIDE_CHAR_SPACER)
                    && primary_char.width() == Some(2)
                {
                    cell_flags = cell_flags | CellFlags::WIDE_CHAR;
                }

                // Get style.
                let mut style = ffi::GhosttyStyle::init_sized();
                unsafe {
                    ffi::ghostty_render_state_row_cells_get(
                        self.row_cells,
                        ffi::GHOSTTY_RENDER_STATE_ROW_CELLS_DATA_STYLE,
                        &mut style as *mut ffi::GhosttyStyle as *mut c_void,
                    );
                }

                // Bold-is-bright: remap palette indices 0-7 to 8-15 when
                // bold is set, matching VTE-based terminal behavior.
                let fg_color = if style.bold
                    && style.fg_color.tag == ffi::GhosttyStyleColorTag::Palette
                    && (unsafe { style.fg_color.value.palette }) < 8
                {
                    let mut bright = style.fg_color;
                    bright.value.palette = unsafe { style.fg_color.value.palette } + 8;
                    bright
                } else {
                    style.fg_color
                };
                let fg_rgb = self.resolve_style_color(fg_color, colors.foreground, &colors.palette);
                let (bg_rgb, has_bg) = if style.bg_color.tag == ffi::GhosttyStyleColorTag::None {
                    (colors.background, false)
                } else {
                    let resolved = self.resolve_style_color(
                        style.bg_color,
                        colors.background,
                        &colors.palette,
                    );
                    (resolved, true)
                };

                // Handle inverse by swapping fg/bg.
                let (final_fg, final_bg, final_has_bg) = if style.inverse {
                    (bg_rgb, fg_rgb, true)
                } else {
                    (fg_rgb, bg_rgb, has_bg)
                };

                let fg = Color::Rgb(final_fg.r, final_fg.g, final_fg.b);
                let bg = if final_has_bg {
                    Color::Rgb(final_bg.r, final_bg.g, final_bg.b)
                } else {
                    Color::Default
                };

                let attrs = CellAttributes {
                    fg,
                    bg,
                    bold: style.bold,
                    italic: style.italic,
                    underline: style.underline != 0,
                    strikethrough: style.strikethrough,
                    inverse: false, // Already handled via color swap.
                    dim: style.faint,
                };

                cache
                    .screen
                    .update_cell(row_idx, col_idx, primary_char, cell_flags, attrs, extra);
                col_idx += 1;
            }

            // Pad remaining columns.
            while col_idx < num_cols {
                cache.screen.update_cell(
                    row_idx,
                    col_idx,
                    ' ',
                    CellFlags::empty(),
                    CellAttributes::default(),
                    None,
                );
                col_idx += 1;
            }

            // Extract soft-wrap flag from raw row.
            let mut raw_row: u64 = 0;
            unsafe {
                ffi::ghostty_render_state_row_get(
                    self.row_iter,
                    ffi::GHOSTTY_RENDER_STATE_ROW_DATA_RAW,
                    &mut raw_row as *mut u64 as *mut c_void,
                );
            }
            let is_wrapped = (raw_row >> 32) & 1 != 0;
            cache.screen.set_row_wrap(row_idx, is_wrapped);

            // Clear per-row dirty flag.
            let clean: bool = false;
            unsafe {
                ffi::ghostty_render_state_row_set(
                    self.row_iter,
                    ffi::GHOSTTY_RENDER_STATE_ROW_OPTION_DIRTY,
                    &clean as *const bool as *const c_void,
                );
            }

            row_idx += 1;
        }

        // Pad remaining rows.
        while row_idx < num_rows {
            for col in 0..num_cols {
                cache.screen.update_cell(
                    row_idx,
                    col,
                    ' ',
                    CellFlags::empty(),
                    CellAttributes::default(),
                    None,
                );
            }
            row_idx += 1;
        }

        // Clear global dirty flag.
        let clean = ffi::GHOSTTY_RENDER_STATE_DIRTY_FALSE;
        unsafe {
            ffi::ghostty_render_state_set(
                self.render_state,
                ffi::GHOSTTY_RENDER_STATE_OPTION_DIRTY,
                &clean as *const i32 as *const c_void,
            );
        }
    }
}

impl Drop for Terminal {
    fn drop(&mut self) {
        unsafe {
            ffi::ghostty_render_state_row_cells_free(self.row_cells);
            ffi::ghostty_render_state_row_iterator_free(self.row_iter);
            ffi::ghostty_render_state_free(self.render_state);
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

// ---------------------------------------------------------------------------
// C callbacks
// ---------------------------------------------------------------------------

/// Write-PTY callback: accumulates response data during feed().
unsafe extern "C" fn write_pty_callback(
    _terminal: ffi::GhosttyTerminal,
    userdata: *mut c_void,
    data: *const u8,
    len: usize,
) {
    if userdata.is_null() || data.is_null() || len == 0 {
        return;
    }
    let state = unsafe { &mut *(userdata as *mut CallbackState) };
    let slice = unsafe { std::slice::from_raw_parts(data, len) };
    state.write_pty_buf.push(slice.to_vec());
}

/// Size callback: responds to XTWINOPS size queries.
unsafe extern "C" fn size_callback(
    _terminal: ffi::GhosttyTerminal,
    userdata: *mut c_void,
    out_size: *mut ffi::GhosttySizeReportSize,
) -> bool {
    if userdata.is_null() || out_size.is_null() {
        return false;
    }
    let state = unsafe { &*(userdata as *const CallbackState) };
    unsafe {
        (*out_size).rows = state.rows;
        (*out_size).columns = state.cols;
        (*out_size).cell_width = state.cell_width;
        (*out_size).cell_height = state.cell_height;
    }
    true
}

/// Device attributes callback: responds to DA1/DA2/DA3 queries.
unsafe extern "C" fn device_attributes_callback(
    _terminal: ffi::GhosttyTerminal,
    _userdata: *mut c_void,
    out_attrs: *mut ffi::GhosttyDeviceAttributes,
) -> bool {
    if out_attrs.is_null() {
        return false;
    }
    unsafe {
        (*out_attrs).primary.conformance_level = ffi::GHOSTTY_DA_CONFORMANCE_VT220;
        (*out_attrs).primary.features[0] = ffi::GHOSTTY_DA_FEATURE_COLUMNS_132;
        (*out_attrs).primary.features[1] = ffi::GHOSTTY_DA_FEATURE_SELECTIVE_ERASE;
        (*out_attrs).primary.features[2] = ffi::GHOSTTY_DA_FEATURE_ANSI_COLOR;
        (*out_attrs).primary.num_features = 3;
        (*out_attrs).secondary.device_type = ffi::GHOSTTY_DA_DEVICE_TYPE_VT220;
        (*out_attrs).secondary.firmware_version = 1;
        (*out_attrs).secondary.rom_cartridge = 0;
        (*out_attrs).tertiary.unit_id = 0;
    }
    true
}

/// XTVERSION callback: returns "tililix" as the terminal name.
unsafe extern "C" fn xtversion_callback(
    _terminal: ffi::GhosttyTerminal,
    _userdata: *mut c_void,
) -> ffi::GhosttyString {
    static VERSION: &[u8] = b"tililix";
    ffi::GhosttyString {
        ptr: VERSION.as_ptr(),
        len: VERSION.len(),
    }
}

/// Bell callback.
unsafe extern "C" fn bell_callback(_terminal: ffi::GhosttyTerminal, userdata: *mut c_void) {
    if userdata.is_null() {
        return;
    }
    let state = unsafe { &mut *(userdata as *mut CallbackState) };
    state.events.push(TerminalEvent::Bell);
}

/// Title-changed callback.
unsafe extern "C" fn title_changed_callback(terminal: ffi::GhosttyTerminal, userdata: *mut c_void) {
    if userdata.is_null() {
        return;
    }
    let state = unsafe { &mut *(userdata as *mut CallbackState) };

    let mut gs = ffi::GhosttyString {
        ptr: std::ptr::null(),
        len: 0,
    };
    let rc = unsafe {
        ffi::ghostty_terminal_get(
            terminal,
            ffi::GHOSTTY_TERMINAL_DATA_TITLE,
            &mut gs as *mut ffi::GhosttyString as *mut c_void,
        )
    };

    let title = if rc == ffi::GHOSTTY_SUCCESS && !gs.ptr.is_null() && gs.len > 0 {
        let bytes = unsafe { std::slice::from_raw_parts(gs.ptr, gs.len) };
        String::from_utf8_lossy(bytes).into_owned()
    } else {
        String::new()
    };

    state.events.push(TerminalEvent::TitleChanged(title));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn conemu_residue_rule() {
        for body in ["1", "7", "12", "4;5", "42;payload", "0;"] {
            assert!(is_conemu_residue(body.as_bytes()), "{body:?}");
        }
        for body in ["", "x1", "3 tests failed", "1a", ";1", "2026-10-04"] {
            assert!(!is_conemu_residue(body.as_bytes()), "{body:?}");
        }
    }

    #[test]
    fn residue_rule_needs_an_empty_title() {
        assert_eq!(desktop_notification_event(b"", b"1"), None);
        assert_eq!(
            desktop_notification_event(b"Build", b"1"),
            Some(TerminalEvent::DesktopNotification {
                title: "Build".into(),
                body: "1".into(),
            })
        );
    }

    #[test]
    fn progress_mapping_clamps_and_drops_unknown_states() {
        use ProgressState::*;
        assert_eq!(
            progress_state(ffi::GHOSTTY_TERMINAL_PROGRESS_STATE_SET, 120),
            Some(Set(100))
        );
        assert_eq!(
            progress_state(ffi::GHOSTTY_TERMINAL_PROGRESS_STATE_SET, -1),
            Some(Set(0))
        );
        assert_eq!(
            progress_state(ffi::GHOSTTY_TERMINAL_PROGRESS_STATE_ERROR, -5),
            Some(Error(None))
        );
        assert_eq!(
            progress_state(ffi::GHOSTTY_TERMINAL_PROGRESS_STATE_PAUSE, 100),
            Some(Paused(Some(100)))
        );
        assert_eq!(progress_state(5, 50), None);
    }
}
