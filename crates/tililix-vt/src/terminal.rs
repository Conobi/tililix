//! High-level terminal state machine.
//!
//! Wraps a libghostty-vt terminal handle and provides a safe, ergonomic Rust
//! interface for feeding input data, querying terminal state, and reading the
//! screen buffer.

use std::cell::Cell;

use crate::callbacks::CallbackState;
use crate::ffi;
use crate::kitty_graphics::{StorageStamp, TickOutcome};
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

/// libghostty's effective colours (program-set ones win over the defaults);
/// see [`Terminal::reported_colors`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReportedColors {
    pub foreground: Option<(u8, u8, u8)>,
    pub background: Option<(u8, u8, u8)>,
    pub cursor: Option<(u8, u8, u8)>,
    pub palette: Option<Box<[(u8, u8, u8); 256]>>,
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
    /// Userdata of `handle`. Fields drop after `Drop::drop` runs, so this is
    /// freed only once the handle that points at it is gone.
    pub(crate) callback_state: ffi::CallbackUserdata,
    rows: usize,
    cols: usize,
    /// Configured scrollback floor in lines; the libghostty-vt limit derived
    /// from it depends on the width, so `resize` reapplies it.
    scrollback_lines: usize,
    /// Working directory set by the embedder. libghostty-vt's own pwd is not
    /// used: OSC 7 and OSC 9;9 overwrite it with raw, unvalidated URLs.
    pwd: Option<std::path::PathBuf>,
    /// Whether the embedder's pane has the keyboard, as last told through
    /// [`Terminal::set_focused`]; what a DECSET 1004 report says.
    focused: bool,
    /// The selection anchor's tracked cells. Fields drop after `Drop::drop`, so they are freed
    /// after the handle, which libghostty allows.
    pub(crate) selection_anchor: std::cell::RefCell<Option<[crate::selection::TrackedPoint; 2]>>,
}

impl Terminal {
    /// Create a new terminal with the given dimensions and scrollback limit.
    ///
    /// At least `max_scrollback` lines of history are kept, at any width and
    /// with any content; up to one page more may be (see
    /// [`scrollback_page_margin`]). Zero means unlimited lines, capped at
    /// [`UNLIMITED_HISTORY_BYTES`] per terminal counted in stored bytes
    /// (compressed history counts at its compressed size, so the cap holds many
    /// times more lines), with new history compressing past
    /// [`RESIDENT_BUDGET_BYTES`] resident; the oldest pages are pruned past the
    /// cap. Not none.
    pub fn new(rows: usize, cols: usize, max_scrollback: usize) -> Result<Self, VtError> {
        let (rows16, cols16) = grid_size(rows, cols)?;
        let render = RenderHandle::new()?;
        let (max_bytes, max_lines) = scrollback_limits(max_scrollback, cols);
        let handle = ffi::terminal_new(cols16, rows16, max_bytes, max_lines)
            .map_err(|(step, rc)| VtError::InitFailed(step, rc))?;
        if max_scrollback == 0 {
            let stored = ffi::terminal_set_scrollback_bytes_mode(
                handle,
                ffi::GHOSTTY_TERMINAL_SCROLLBACK_BYTES_MODE_STORED,
            )
            .and_then(|()| {
                ffi::terminal_set_scrollback_resident_budget(handle, Some(RESIDENT_BUDGET_BYTES))
            });
            if let Err((step, rc)) = stored {
                ffi::terminal_free(handle);
                return Err(VtError::InitFailed(step, rc));
            }
        }

        let rc = ffi::terminal_opt_lazy_reflow(handle, Some(&true));
        if rc != ffi::GHOSTTY_SUCCESS {
            // Not fatal: a resize then reflows everything at once, as upstream does.
            log::warn!("libghostty-vt refused lazy reflow: code {rc}");
        }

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
        // Grapheme clustering on, as Ghostty ships it: without it `⚠️` is one
        // cell and its colour emoji shrinks to fit. Programs can still reset it.
        if !ffi::terminal_set_mode_default(handle, ffi::GHOSTTY_MODE_GRAPHEME_CLUSTER, true) {
            log::warn!("libghostty-vt refused grapheme clustering as a default");
        }
        if !ffi::terminal_set_clipboard_write_max_bytes(handle, crate::clipboard::WRITE_MAX_BYTES) {
            log::warn!("libghostty-vt refused the OSC 5522 write limit; it stays at 64 MiB");
        }

        let mut terminal = Terminal {
            handle,
            render,
            force_full: false,
            callback_state,
            rows,
            cols,
            scrollback_lines: max_scrollback,
            pwd: None,
            focused: false,
            selection_anchor: std::cell::RefCell::new(None),
        };
        // libghostty starts with a 0x0 px terminal; Kitty image placements
        // sized in rows/cols would then be 0 px. Sync the default cell size
        // so the pixel dimensions are never zero.
        terminal.ghostty_resize(cols16, rows16);
        Ok(terminal)
    }

    /// Create a terminal that keeps no history at all, as opposed to
    /// `Terminal::new(rows, cols, 0)`, which keeps unlimited history.
    ///
    /// Uses upstream's "no scrollback" switch (a zero byte cap); resizes leave
    /// it alone.
    pub fn without_scrollback(rows: usize, cols: usize) -> Result<Self, VtError> {
        let terminal = Self::new(rows, cols, 0)?;
        if let Err((step, rc)) = ffi::terminal_set_scrollback_limits(terminal.handle, Some(0), None)
        {
            return Err(VtError::InitFailed(step, rc));
        }
        Ok(terminal)
    }

    /// Pushes `cols x rows` and the current cell size to libghostty.
    ///
    /// libghostty derives its pixel dimensions (used to size Kitty image
    /// placements) from these values. With an unchanged grid this does not
    /// reflow, but it re-sends an in-band size report when mode 2048 is on.
    fn ghostty_resize(&mut self, cols: u16, rows: u16) {
        ffi::terminal_resize(
            self.raw_handle_mut(),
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
        let was_reporting = self.is_focus_reporting();
        ffi::terminal_vt_write(self.raw_handle_mut(), bytes);
        // Ghostty answers DECSET 1004 with the current focus; libghostty-vt
        // leaves that to the embedder. Only an off→on edge per feed is seen.
        if !was_reporting && self.is_focus_reporting() {
            if let Some(report) = focus_report(self.focused) {
                let mut buf = self.callback_state.write_pty_buf.take();
                buf.push(&report);
                self.callback_state.write_pty_buf.set(buf);
            }
        }
        self.callback_state.end_feed();
    }

    /// Records whether the pane has the keyboard (focus inside the active
    /// window) and returns the `CSI I` / `CSI O` report to write to the PTY:
    /// `Some` only when the focus changed and DECSET 1004 is on.
    pub fn set_focused(&mut self, focused: bool) -> Option<Vec<u8>> {
        if std::mem::replace(&mut self.focused, focused) == focused || !self.is_focus_reporting() {
            return None;
        }
        focus_report(focused)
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
    /// Unlimited scrollback (zero lines) keeps its `usize::MAX` line limit
    /// and its byte cap: no page margin applies, so this must not touch them.
    fn apply_scrollback_limit(&mut self, margin: usize) {
        if self.scrollback_lines == 0 {
            return;
        }
        let max_lines = self.scrollback_lines.saturating_add(margin);
        if let Err((step, rc)) =
            ffi::terminal_set_scrollback_limits(self.raw_handle_mut(), None, Some(max_lines))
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
        ffi::terminal_reset(self.raw_handle_mut());
        self.force_full = true;
    }

    /// The raw handle for `ffi` wrappers that only read the terminal.
    /// Grid refs held across a call (`ffi::ScreenRows`) rely on no mutation
    /// happening through `&self`, so a mutating call takes
    /// [`Terminal::raw_handle_mut`] instead.
    pub(crate) fn raw_handle(&self) -> ffi::GhosttyTerminal {
        self.handle
    }

    /// The raw handle for `ffi` wrappers that change the terminal.
    pub(crate) fn raw_handle_mut(&mut self) -> ffi::GhosttyTerminal {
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

    /// Sets the Kitty image memory of both screens, in bytes. Lowering evicts the oldest
    /// images until the rest fits; 0 deletes every image and placement and refuses new
    /// transmissions.
    pub fn set_kitty_image_storage_limit(&mut self, bytes: u64) -> Result<(), VtError> {
        let rc = ffi::terminal_opt_kitty_image_storage_limit(self.raw_handle_mut(), &bytes);
        if rc == ffi::GHOSTTY_SUCCESS {
            Ok(())
        } else {
            Err(VtError::InitFailed("kitty_image_storage_limit", rc))
        }
    }

    /// The Kitty image memory in force, in bytes.
    pub fn kitty_image_storage_limit(&self) -> Option<u64> {
        ffi::terminal_data_kitty_image_storage_limit(self.handle).ok()
    }

    /// Terminal size in pixels `(width, height)` as libghostty sees it.
    pub fn pixel_size(&self) -> (u32, u32) {
        ffi::terminal_pixel_size(self.handle)
    }

    /// Names the terminfo entry this terminal runs as: the XTGETTCAP `TN` answer
    /// (silent until set). libghostty-vt copies the name and refuses one over
    /// 128 bytes, leaving the previous name in place.
    pub fn set_terminfo_name(&mut self, name: &str) -> Result<(), VtError> {
        let string = ffi::GhosttyString {
            ptr: name.as_ptr(),
            len: name.len(),
        };
        match ffi::terminal_opt_terminfo_name(self.raw_handle_mut(), &string) {
            ffi::GHOSTTY_SUCCESS => Ok(()),
            rc => Err(VtError::InitFailed("terminal_opt_terminfo_name", rc)),
        }
    }

    /// Sets the cursor DECSCUSR 0 (`CSI 0 q`, terminfo's `Se`) resets to: the
    /// embedder's configured cursor rather than libghostty's steady block. Does
    /// not move the cursor now; feed the DECSCUSR for that.
    pub fn set_default_cursor(&mut self, shape: crate::snapshot::CursorShape, blinking: bool) {
        let handle = self.raw_handle_mut();
        let style = shape.to_ffi();
        let ok = ffi::terminal_opt_default_cursor_style(handle, Some(&style))
            == ffi::GHOSTTY_SUCCESS
            && ffi::terminal_opt_default_cursor_blink(handle, Some(&blinking))
                == ffi::GHOSTTY_SUCCESS;
        if !ok {
            log::warn!("libghostty-vt refused the default cursor; CSI 0 q keeps its old shape");
        }
    }

    /// Sets libghostty's default colours: what cells draw with and OSC
    /// 10/11/12 and OSC 4 queries report until a program sets its own, and
    /// what OSC 110/111/112/104 restore. `palette` replaces the leading
    /// entries of the stock xterm palette (at most 256); `cursor: None` leaves
    /// the cursor in the text colour. Colours a program set stay in force, as
    /// in Ghostty. The next snapshot re-resolves every cell.
    pub fn set_default_colors(
        &mut self,
        fg: (u8, u8, u8),
        bg: (u8, u8, u8),
        cursor: Option<(u8, u8, u8)>,
        palette: &[(u8, u8, u8)],
    ) {
        let rgb = |(r, g, b): (u8, u8, u8)| ffi::GhosttyColorRgb { r, g, b };
        let handle = self.raw_handle_mut();
        let mut ok = [
            (ffi::GHOSTTY_TERMINAL_OPT_COLOR_FOREGROUND, Some(fg)),
            (ffi::GHOSTTY_TERMINAL_OPT_COLOR_BACKGROUND, Some(bg)),
            (ffi::GHOSTTY_TERMINAL_OPT_COLOR_CURSOR, cursor),
        ]
        .into_iter()
        .all(|(option, c)| ffi::terminal_set_default_color(handle, option, c.map(rgb)));
        // Start from the stock palette so a shorter `palette` than last time
        // does not keep stale entries past its end.
        ok &= ffi::terminal_set_default_palette(handle, None);
        match ffi::terminal_palette(handle, ffi::GHOSTTY_TERMINAL_DATA_COLOR_PALETTE_DEFAULT) {
            Some(mut full) => {
                for (slot, &c) in full.iter_mut().zip(palette) {
                    *slot = rgb(c);
                }
                ok &= ffi::terminal_set_default_palette(handle, Some(&full));
            }
            None => ok = false,
        }
        if !ok {
            log::warn!(
                "libghostty-vt refused a default colour; colour queries may report stale ones"
            );
        }
    }

    /// The colours a query would report now: `(foreground, background,
    /// cursor, palette)`, program-set ones included; `None` when unset.
    pub fn reported_colors(&self) -> ReportedColors {
        let get = |data| ffi::terminal_color(self.handle, data).map(|c| (c.r, c.g, c.b));
        let palette = ffi::terminal_palette(self.handle, ffi::GHOSTTY_TERMINAL_DATA_COLOR_PALETTE)
            .map(|p| Box::new(p.map(|c| (c.r, c.g, c.b))));
        ReportedColors {
            foreground: get(ffi::GHOSTTY_TERMINAL_DATA_COLOR_FOREGROUND),
            background: get(ffi::GHOSTTY_TERMINAL_DATA_COLOR_BACKGROUND),
            cursor: get(ffi::GHOSTTY_TERMINAL_DATA_COLOR_CURSOR),
            palette,
        }
    }

    /// Scroll the viewport by a delta (negative = up/into history, positive = down).
    pub fn scroll_viewport_delta(&mut self, delta: isize) {
        let sv = ffi::GhosttyTerminalScrollViewport {
            tag: ffi::GHOSTTY_TERMINAL_SCROLL_VIEWPORT_DELTA,
            value: ffi::GhosttyTerminalScrollViewportValue { delta },
        };
        ffi::terminal_scroll_viewport(self.raw_handle_mut(), sv);
        self.force_full = true;
    }

    /// Scroll the viewport to the bottom (active area).
    pub fn scroll_viewport_bottom(&mut self) {
        let sv = ffi::GhosttyTerminalScrollViewport {
            tag: ffi::GHOSTTY_TERMINAL_SCROLL_VIEWPORT_BOTTOM,
            value: ffi::GhosttyTerminalScrollViewportValue { _padding: [0; 2] },
        };
        ffi::terminal_scroll_viewport(self.raw_handle_mut(), sv);
        self.force_full = true;
    }

    /// Scrolls so SCREEN row `row` (the scrollbar offset's row space) becomes
    /// the first viewport row; libghostty clamps it to the top of the active
    /// area. Forces the next snapshot to copy every row, since libghostty does
    /// not mark this scroll dirty.
    pub fn scroll_viewport_to_row(&mut self, row: u64) {
        let sv = ffi::GhosttyTerminalScrollViewport {
            tag: ffi::GHOSTTY_TERMINAL_SCROLL_VIEWPORT_ROW,
            value: ffi::GhosttyTerminalScrollViewportValue {
                row: usize::try_from(row).unwrap_or(usize::MAX),
            },
        };
        ffi::terminal_scroll_viewport(self.raw_handle_mut(), sv);
        self.force_full = true;
    }

    /// The screen libghostty shows now.
    pub fn active_screen(&self) -> crate::snapshot::ScreenKey {
        if ffi::terminal_alternate_screen(self.handle) {
            crate::snapshot::ScreenKey::Alternate
        } else {
            crate::snapshot::ScreenKey::Primary
        }
    }

    /// Advances the active screen's playing Kitty animations to `now_ms`.
    ///
    /// `now_ms` is a monotonic clock the caller keeps for the terminal's whole
    /// life (same origin on every call). At most one frame per animation per
    /// call; late calls slow playback, nothing is skipped. Needs `&mut`:
    /// storage handles and image pointers die with the tick.
    pub fn kitty_animation_tick(&mut self, now_ms: u64) -> TickOutcome {
        let screen = self.active_screen();
        let Some(storage) = ffi::terminal_kitty_graphics(self.raw_handle_mut()) else {
            return TickOutcome {
                advanced: false,
                next_ms: None,
                generation: 0,
                screen,
            };
        };
        let before = ffi::kitty_data_generation(storage).unwrap_or(0);
        let next_ms = ffi::kitty_animation_tick(storage, now_ms);
        // The storage handle itself stays valid across the tick.
        let generation = ffi::kitty_data_generation(storage).unwrap_or(0);
        TickOutcome {
            advanced: generation != before,
            next_ms,
            generation,
            screen,
        }
    }

    /// The active screen's storage generation, `None` while Kitty graphics are off.
    pub(crate) fn kitty_stamp(&self) -> Option<StorageStamp> {
        let storage = ffi::terminal_kitty_graphics(self.raw_handle())?;
        Some(StorageStamp {
            screen: self.active_screen(),
            generation: ffi::kitty_data_generation(storage).unwrap_or(0),
        })
    }

    /// Scrollback rows the active screen stores (SCREEN rows `0..n` are history).
    pub fn scrollback_rows(&self) -> u64 {
        ffi::terminal_scrollback_rows(self.handle) as u64
    }

    /// The stored-bytes cap that history is sized against: [`UNLIMITED_HISTORY_BYTES`]
    /// for every pane. A pane with a finite line limit has no byte cap of its own, so
    /// this is the reference figure (the search copy's ceiling is a quarter of it).
    pub fn history_bytes_cap(&self) -> usize {
        UNLIMITED_HISTORY_BYTES
    }

    /// Bytes the primary screen's history counts against a stored cap; O(1),
    /// unlike [`Terminal::memory_usage`].
    pub fn history_stored_bytes(&self) -> usize {
        ffi::terminal_scrollback_stored_bytes(self.handle)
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

    /// The cursor Up/Down presses, one per line, that a wheel turn of
    /// `lines` (negative = up) becomes under alternate scroll: on the
    /// alternate screen, without mouse tracking, with DECSET 1007 set, as in
    /// xterm and Ghostty. The keys follow DECCKM. `None` when the wheel
    /// should scroll the viewport or be reported to the program instead.
    pub fn alternate_scroll_keys(&self, lines: isize) -> Option<Vec<u8>> {
        let applies = ffi::terminal_alternate_screen(self.handle)
            && !self.is_mouse_tracking()
            && ffi::terminal_mode(self.handle, ffi::GHOSTTY_MODE_ALTERNATE_SCROLL).unwrap_or(false);
        if !applies {
            return None;
        }
        let application =
            ffi::terminal_mode(self.handle, ffi::GHOSTTY_MODE_CURSOR_KEYS).unwrap_or(false);
        let key: &[u8] = match (lines < 0, application) {
            (true, false) => b"\x1b[A",
            (false, false) => b"\x1b[B",
            (true, true) => b"\x1bOA",
            (false, true) => b"\x1bOB",
        };
        Some(key.repeat(lines.unsigned_abs()))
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

/// Byte cap on the history of a terminal whose scrollback limit is zero.
///
/// Counted in stored bytes (see [`Terminal::new`]): the oldest pages are pruned
/// past it, so it bounds the memory history takes when the line limit is unlimited.
pub(crate) const UNLIMITED_HISTORY_BYTES: usize = 1 << 30;

/// Resident bytes above which a zero-scrollback terminal compresses one old
/// page per new page, so a feed never holds much more than this uncompressed.
pub(crate) const RESIDENT_BUDGET_BYTES: usize = 64 << 20;

/// libghostty-vt `(max_bytes, max_lines)` limits that keep at least `lines`.
///
/// The byte cap is lifted (its default of 10 000 bytes would prune first).
/// Zero lines means unlimited lines under an [`UNLIMITED_HISTORY_BYTES`] cap;
/// the line limit is `usize::MAX`, sent explicitly because a NULL would
/// restore upstream's default. The `Some(0)` byte cap is upstream's "no
/// scrollback" switch and is never used here.
fn scrollback_limits(lines: usize, cols: usize) -> (Option<usize>, Option<usize>) {
    if lines == 0 {
        (Some(UNLIMITED_HISTORY_BYTES), Some(usize::MAX))
    } else {
        (
            None,
            Some(lines.saturating_add(scrollback_page_margin(cols))),
        )
    }
}

/// The focus report bytes; `None` (logged) if libghostty refuses to encode it.
fn focus_report(focused: bool) -> Option<Vec<u8>> {
    crate::input::encode_focus(focused)
        .map_err(|e| log::warn!("focus report not sent: {e}"))
        .ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::osc8;

    #[test]
    fn every_pane_reports_the_one_gigabyte_history_reference() {
        for lines in [0, 5_000] {
            let term = Terminal::new(5, 40, lines).expect("terminal");
            assert_eq!(term.history_bytes_cap(), 1 << 30);
        }
    }

    /// The byte cap is lifted, not left at libghostty's 10 000-byte default:
    /// a history far larger than that is kept.
    #[test]
    fn a_lifted_byte_cap_keeps_a_history_far_past_ten_thousand_bytes() {
        let mut term = Terminal::new(5, 40, 200_000).expect("terminal");
        let lines: String = (0..100_000).map(|n| format!("line {n}\r\n")).collect();
        term.feed(lines.as_bytes());
        assert!(
            term.scrollback_rows() >= 99_000,
            "history kept: {}",
            term.scrollback_rows()
        );
    }

    /// Zero means unlimited lines under a 1 GiB byte cap: the lines are
    /// explicitly `usize::MAX` (reported as `NO_VALUE`; a NULL would restore
    /// upstream's default) and a resize changes neither limit.
    #[test]
    fn a_zero_scrollback_sets_both_limits_to_unlimited_and_keeps_them_through_resizes() {
        let mut term = Terminal::new(5, 40, 0).expect("terminal");
        let unlimited = Err(ffi::GHOSTTY_NO_VALUE);
        let capped = Ok(1usize << 30);
        let limits = |t: &Terminal| {
            (
                ffi::terminal_data_scrollback_max_bytes(t.handle),
                ffi::terminal_data_scrollback_max_lines(t.handle),
            )
        };
        assert_eq!(limits(&term), (capped, unlimited));
        let lines: String = (0..3_000).map(|n| format!("line {n}\r\n")).collect();
        let empty = ffi::terminal_scrollback_stored_bytes(term.handle);
        term.feed(lines.as_bytes());
        assert!(ffi::terminal_scrollback_stored_bytes(term.handle) > empty);
        assert_eq!(term.scrollback_rows(), 3_000 - 5 + 1);
        term.resize(5, 7).expect("resize");
        term.resize(9, 200).expect("resize");
        assert_eq!(limits(&term), (capped, unlimited));
        term.feed(lines.as_bytes());
        assert!(
            term.scrollback_rows() >= 6_000 - 9,
            "{}",
            term.scrollback_rows()
        );
    }

    /// A finite scrollback keeps the logical cap: without compression the stored
    /// bytes are the page bytes.
    #[test]
    fn a_finite_scrollback_counts_page_bytes_in_stored_bytes() {
        let mut term = Terminal::new(5, 40, 5_000).expect("terminal");
        let lines: String = (0..3_000).map(|n| format!("line {n}\r\n")).collect();
        term.feed(lines.as_bytes());
        let usage = term.memory_usage();
        assert_eq!(usage.compressed_pages, 0);
        assert_eq!(usage.stored_bytes, usage.resident_bytes);
    }

    #[test]
    fn a_vs16_emoji_is_two_cells_wide_until_a_program_turns_clustering_off() {
        let wide = |t: &mut Terminal, bytes: &str| {
            t.feed(bytes.as_bytes());
            let snap = t.snapshot();
            snap.screen()
                .cell(0, 0)
                .flags
                .contains(crate::CellFlags::WIDE_CHAR)
        };
        let mut t = Terminal::new(5, 20, 0).expect("terminal");
        assert!(wide(&mut t, "\u{26A0}\u{FE0F}"), "on by default");
        t.reset();
        assert!(wide(&mut t, "\u{26A0}\u{FE0F}"), "still on after RIS");
        t.reset();
        assert!(
            !wide(&mut t, "\x1b[?2027l\u{26A0}\u{FE0F}"),
            "a program can opt out"
        );
        t.reset();
        assert!(
            !wide(&mut t, "\u{26A0}"),
            "text presentation stays one cell"
        );
    }

    /// Replies to `bytes`, each whole.
    fn replies_to(t: &mut Terminal, bytes: &[u8]) -> Vec<Vec<u8>> {
        let mut out = crate::callbacks::Replies::default();
        t.feed(bytes);
        t.drain_write_pty_into(&mut out);
        out.iter().map(<[u8]>::to_vec).collect()
    }

    #[test]
    fn xtgettcap_tn_answers_the_configured_terminfo_name_and_only_that() {
        let mut t = Terminal::new(5, 20, 0).expect("terminal");
        let tn = b"\x1bP+q544E\x1b\\";
        assert!(replies_to(&mut t, tn).is_empty(), "no name set, no answer");
        t.set_terminfo_name("xterm-tililix").expect("a short name");
        let hex: String = "xterm-tililix"
            .bytes()
            .map(|b| format!("{b:02X}"))
            .collect();
        assert_eq!(
            replies_to(&mut t, tn),
            [format!("\x1bP1+r544E={hex}\x1b\\").into_bytes()]
        );
        t.set_terminfo_name("xterm-256color").expect("replaces it");
        let hex: String = "xterm-256color"
            .bytes()
            .map(|b| format!("{b:02X}"))
            .collect();
        assert_eq!(
            replies_to(&mut t, tn),
            [format!("\x1bP1+r544E={hex}\x1b\\").into_bytes()]
        );
    }

    #[test]
    fn a_terminfo_name_over_128_bytes_is_refused_and_keeps_the_old_one() {
        let mut t = Terminal::new(5, 20, 0).expect("terminal");
        t.set_terminfo_name("xterm-tililix").expect("a short name");
        assert!(t.set_terminfo_name(&"x".repeat(129)).is_err());
        let replies = replies_to(&mut t, b"\x1bP+q544E\x1b\\");
        assert_eq!(replies.len(), 1);
        assert!(
            replies[0].starts_with(b"\x1bP1+r544E=787465726D2D74696C696C6978"),
            "{replies:?}"
        );
    }

    #[test]
    fn decscusr_zero_restores_the_cursor_the_embedder_set_as_default() {
        use crate::snapshot::CursorShape;
        let cursor = |t: &mut Terminal| t.snapshot().cursor().expect("cursor");
        let mut t = Terminal::new(5, 20, 0).expect("terminal");
        t.feed(b"\x1b[0 q");
        assert_eq!(
            cursor(&mut t).shape,
            CursorShape::Block,
            "libghostty's own default"
        );

        t.set_default_cursor(CursorShape::Bar, true);
        t.feed(b"\x1b[3 q");
        assert_eq!(
            cursor(&mut t).shape,
            CursorShape::Underline,
            "a program's choice"
        );
        t.feed(b"\x1b[0 q");
        let restored = cursor(&mut t);
        assert_eq!(
            (restored.shape, restored.blinking),
            (CursorShape::Bar, true)
        );

        t.set_default_cursor(CursorShape::Underline, false);
        t.feed(b"\x1b[5 q\x1b[0 q");
        let restored = cursor(&mut t);
        assert_eq!(
            (restored.shape, restored.blinking),
            (CursorShape::Underline, false)
        );
    }

    #[test]
    fn a_program_restoring_the_cursor_on_exit_keeps_the_default_blink() {
        use crate::snapshot::CursorShape;
        let blinking = |t: &mut Terminal| t.snapshot().cursor().expect("cursor").blinking;
        let mut t = Terminal::new(5, 20, 0).expect("terminal");
        t.set_default_cursor(CursorShape::Bar, true);
        // terminfo's cnorm, which nano and less send on exit: ?12l stops
        // blinking for good unless the configured default blink wins.
        t.feed(b"\x1b[?12l\x1b[?25h");
        assert!(blinking(&mut t), "mode 12 is ignored");
        t.feed(b"\x1b[2 q");
        assert!(!blinking(&mut t), "DECSCUSR still applies");
        t.feed(b"\x1b[0 q");
        assert!(blinking(&mut t), "and CSI 0 q restores the default");
    }

    /// A terminal with fg `#c0c5ce`, bg `#2b303b`, cursor `#ff8800` and
    /// palette entry 1 `#bf616a`.
    fn coloured() -> Terminal {
        let mut t = Terminal::new(4, 20, 0).expect("terminal");
        let mut ansi = [(0, 0, 0); 16];
        ansi[1] = (0xbf, 0x61, 0x6a);
        t.set_default_colors(
            (0xc0, 0xc5, 0xce),
            (0x2b, 0x30, 0x3b),
            Some((0xff, 0x88, 0x00)),
            &ansi,
        );
        t
    }

    /// Without colours libghostty has nothing to report and stays silent.
    #[test]
    fn colour_queries_go_unanswered_before_colours_are_set() {
        let mut t = Terminal::new(4, 20, 0).expect("terminal");
        assert!(replies_to(&mut t, b"\x1b]11;?\x1b\\\x1b]10;?\x07").is_empty());
    }

    /// Each query is answered in `rgb:rrrr/gggg/bbbb`, ended like the query.
    #[test]
    fn colour_queries_report_the_default_colours_with_the_query_terminator() {
        let mut t = coloured();
        assert_eq!(
            replies_to(&mut t, b"\x1b]11;?\x1b\\"),
            [b"\x1b]11;rgb:2b2b/3030/3b3b\x1b\\".to_vec()]
        );
        assert_eq!(
            replies_to(&mut t, b"\x1b]10;?\x07"),
            [b"\x1b]10;rgb:c0c0/c5c5/cece\x07".to_vec()]
        );
        assert_eq!(
            replies_to(&mut t, b"\x1b]12;?\x07"),
            [b"\x1b]12;rgb:ffff/8888/0000\x07".to_vec()]
        );
        assert_eq!(
            replies_to(&mut t, b"\x1b]4;1;?\x07"),
            [b"\x1b]4;1;rgb:bfbf/6161/6a6a\x07".to_vec()]
        );
    }

    /// Entries past the given palette keep the stock xterm colours.
    #[test]
    fn palette_entries_past_the_scheme_keep_the_xterm_colours() {
        let mut t = coloured();
        assert_eq!(
            replies_to(&mut t, b"\x1b]4;16;?\x07\x1b]4;231;?\x07"),
            [
                b"\x1b]4;16;rgb:0000/0000/0000\x07".to_vec(),
                b"\x1b]4;231;rgb:ffff/ffff/ffff\x07".to_vec()
            ]
        );
    }

    /// A program's OSC 11 wins until OSC 111 restores the default, and it
    /// survives a scheme change, as in Ghostty.
    #[test]
    fn a_program_set_colour_is_reported_until_reset() {
        let mut t = coloured();
        t.feed(b"\x1b]11;#010203\x07\x1b]4;1;#040506\x07");
        assert_eq!(t.reported_colors().background, Some((1, 2, 3)));
        t.set_default_colors((9, 9, 9), (8, 8, 8), Some((7, 7, 7)), &[(6, 6, 6); 16]);
        assert_eq!(
            replies_to(&mut t, b"\x1b]11;?\x07\x1b]4;1;?\x07"),
            [
                b"\x1b]11;rgb:0101/0202/0303\x07".to_vec(),
                b"\x1b]4;1;rgb:0404/0505/0606\x07".to_vec()
            ]
        );
        assert_eq!(
            ffi::terminal_color(
                t.raw_handle(),
                ffi::GHOSTTY_TERMINAL_DATA_COLOR_BACKGROUND_DEFAULT
            ),
            Some(ffi::GhosttyColorRgb { r: 8, g: 8, b: 8 })
        );
        t.feed(b"\x1b]111\x07\x1b]104\x07");
        let colors = t.reported_colors();
        assert_eq!(colors.background, Some((8, 8, 8)));
        assert_eq!(colors.palette.expect("palette")[1], (6, 6, 6));
        assert_eq!(
            ffi::terminal_color(
                t.raw_handle(),
                ffi::GHOSTTY_TERMINAL_DATA_COLOR_FOREGROUND_DEFAULT
            ),
            Some(ffi::GhosttyColorRgb { r: 9, g: 9, b: 9 })
        );
    }

    /// Adversary: a palette longer than 256 entries is cut, not overrun.
    #[test]
    fn an_oversized_palette_is_cut_at_256() {
        let mut t = Terminal::new(4, 20, 0).expect("terminal");
        t.set_default_colors((0, 0, 0), (0, 0, 0), None, &[(5, 5, 5); 300]);
        let palette = t.reported_colors().palette.expect("palette");
        assert!(palette.iter().all(|&c| c == (5, 5, 5)));
    }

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

    /// A terminal on the alternate screen, as a pager leaves it.
    fn on_alternate_screen() -> Terminal {
        let mut t = Terminal::new(4, 20, 100).expect("terminal");
        t.feed(b"\x1b[?1049h");
        t
    }

    #[test]
    fn the_wheel_on_the_alternate_screen_sends_one_normal_cursor_key_per_line() {
        let t = on_alternate_screen();
        assert_eq!(
            t.alternate_scroll_keys(-3).as_deref(),
            Some(&b"\x1b[A\x1b[A\x1b[A"[..])
        );
        assert_eq!(
            t.alternate_scroll_keys(3).as_deref(),
            Some(&b"\x1b[B\x1b[B\x1b[B"[..])
        );
    }

    #[test]
    fn application_cursor_mode_turns_the_wheel_into_ss3_cursor_keys() {
        let mut t = on_alternate_screen();
        t.feed(b"\x1b[?1h");
        assert_eq!(
            t.alternate_scroll_keys(-2).as_deref(),
            Some(&b"\x1bOA\x1bOA"[..])
        );
        assert_eq!(t.alternate_scroll_keys(1).as_deref(), Some(&b"\x1bOB"[..]));
    }

    #[test]
    fn resetting_alternate_scroll_leaves_the_wheel_without_keys() {
        let mut t = on_alternate_screen();
        t.feed(b"\x1b[?1007l");
        assert_eq!(t.alternate_scroll_keys(3), None);
        t.feed(b"\x1b[?1007h");
        assert!(t.alternate_scroll_keys(3).is_some());
    }

    #[test]
    fn the_primary_screen_never_turns_the_wheel_into_keys() {
        let mut t = Terminal::new(4, 20, 100).expect("terminal");
        assert_eq!(t.alternate_scroll_keys(-3), None);
        t.feed(b"\x1b[?1049h\x1b[?1049l");
        assert_eq!(t.alternate_scroll_keys(-3), None);
    }

    #[test]
    fn mouse_tracking_on_the_alternate_screen_keeps_the_wheel_a_mouse_report() {
        let mut t = on_alternate_screen();
        t.feed(b"\x1b[?1000h");
        assert_eq!(t.alternate_scroll_keys(3), None);
    }

    #[test]
    fn active_screen_follows_the_alternate_screen() {
        use crate::snapshot::ScreenKey;
        let mut t = Terminal::new(4, 20, 0).expect("terminal");
        assert_eq!(t.active_screen(), ScreenKey::Primary);
        t.feed(b"\x1b[?1049h");
        assert_eq!(t.active_screen(), ScreenKey::Alternate);
        t.feed(b"\x1b[?1049l");
        assert_eq!(t.active_screen(), ScreenKey::Primary);
    }
}
