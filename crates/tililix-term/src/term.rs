//! The terminal behind a pane's lock: one [`Engine`], its [`Effects`], and the host-side state the
//! engine does not keep (the validated working directory, the request sink, the parked input).
//!
//! Everything here runs under the pane lock, on the parse thread or the UI thread. `Term` does not
//! deref to `Engine`: callers reach it through [`Term::engine`] and [`Term::engine_mut`], and wrap
//! nothing the engine already says well.

use std::fmt;
use std::num::NonZeroU64;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use tililix_engine::clipboard::{ClipboardLocation, ClipboardPolicy};
use tililix_engine::effects::{
    Answer, ClipboardContents, DrainBudget, Effect, Effects, HostText, Request, RequestId,
};
use tililix_engine::engine::{
    CursorDefault, DefaultColours, Engine, HostConfig, HostError, HostInfo, HostLive,
};
use tililix_engine::graphics::request::FileMediums;
use tililix_engine::graphics::store::GraphicsConfig;
use tililix_engine::parser::{Terminator, ValidatedLimits};
use tililix_engine::storage::batch::{MaintainBudget, WorkRemaining};
use tililix_engine::storage::{
    BudgetError, HistoryBudget, HistoryMode, ResizeError, ResizeReport, Size, SizeError,
};

use crate::events::{PendingClipboardRead, TerminalEvent};

/// Most input parked behind an unanswered Kitty request, in bytes. Past it the request is cancelled
/// and the input flows, so a sink that never answers cannot grow the pane's memory without bound.
pub const MAX_PARKED_BYTES: usize = 8 << 20;

/// Input a suspending request holds back, with the request that holds it.
#[derive(Debug, PartialEq, Eq)]
pub struct Parked {
    /// Bytes to feed, in order, once the request is resolved.
    pub bytes: Vec<u8>,
    /// The request the feed is suspended on.
    pub on: RequestId,
}

/// Why a `Term` or one of its host calls was refused.
#[derive(Debug)]
#[non_exhaustive]
pub enum TermError {
    /// The host values were refused (oversized grid or cell size).
    Host(HostError),
    /// The scrollback budget was refused.
    Budget(BudgetError),
    /// The grid would exceed the cell cap.
    Size(SizeError),
    /// A resize would exceed the cell cap.
    Resize(ResizeError),
}

impl fmt::Display for TermError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            TermError::Host(e) => write!(f, "host values refused: {e:?}"),
            TermError::Budget(e) => write!(f, "scrollback budget refused: {e:?}"),
            TermError::Size(e) => write!(f, "grid size refused: {e:?}"),
            TermError::Resize(e) => write!(f, "resize refused: {e:?}"),
        }
    }
}

impl std::error::Error for TermError {}

/// What a pane's terminal is built from.
///
/// The text fields are validated by `Term::new`: a value the engine refuses (not printable ASCII,
/// over 64 bytes) keeps the product default and logs one warning.
#[derive(Debug, Clone)]
pub struct TermConfig {
    /// Initial rows.
    pub rows: u16,
    /// Initial columns.
    pub cols: u16,
    /// Scrollback lines kept on the primary screen; 0 sets no line limit (the default byte budget
    /// still applies, 1 GiB stored), as the profile contract says.
    pub scrollback_lines: usize,
    /// The TERM name XTGETTCAP reports.
    pub terminfo_name: String,
    /// The XTVERSION text.
    pub xtversion: String,
    /// Whether the pane starts with keyboard focus.
    pub focused: bool,
    /// What programs may do with the clipboard.
    pub clipboard: ClipboardPolicy,
    /// `None` keeps Kitty graphics off.
    pub graphics: Option<GraphicsConfig>,
    /// Kitty file and shared-memory media switch.
    pub file_mediums: FileMediums,
    /// Cell size in device pixels; `(0, 0)` while unknown.
    pub cell_px: (u32, u32),
    /// The theme colours a reset returns to.
    pub colours: DefaultColours,
    /// The cursor DECSCUSR 0 returns to.
    pub cursor: CursorDefault,
    /// Fixed seed of the engine's table hashes, for tests; `None` draws it from the OS.
    #[doc(hidden)]
    pub seed: Option<NonZeroU64>,
}

impl TermConfig {
    /// A deterministic 80x24-style configuration for tests: 100 lines of scrollback, no graphics,
    /// no clipboard access and a fixed table seed.
    #[doc(hidden)]
    pub fn test(rows: u16, cols: u16) -> TermConfig {
        TermConfig {
            rows,
            cols,
            scrollback_lines: 100,
            terminfo_name: "xterm-tililix-256color".into(),
            xtversion: "tililix-test 1".into(),
            focused: false,
            clipboard: ClipboardPolicy::DENY_ALL,
            graphics: None,
            file_mediums: FileMediums::Off,
            cell_px: (0, 0),
            colours: DefaultColours::default(),
            cursor: CursorDefault::default(),
            seed: Some(NonZeroU64::MIN),
        }
    }

    /// The engine's host configuration: the product defaults with this configuration laid over
    /// them, and the DA2 firmware number the app answers with.
    ///
    /// # Errors
    ///
    /// [`TermError::Budget`] when the scrollback budget is invalid.
    pub fn host(&self) -> Result<HostConfig, TermError> {
        let size = Size {
            rows: self.rows,
            cols: self.cols,
        };
        let mut host = match self.seed {
            Some(seed) => HostConfig::product_seeded(size, seed),
            None => HostConfig::product(size),
        };
        if let Some(name) = text_or_warn("terminfo name", &self.terminfo_name) {
            host.terminfo_name = name;
        }
        if let Some(version) = text_or_warn("XTVERSION text", &self.xtversion) {
            host.xtversion = version;
        }
        host.da2_firmware = 1;
        host.history = match u64::try_from(self.scrollback_lines) {
            Ok(0) => HistoryMode::On(HistoryBudget::default()),
            Ok(lines) => {
                let d = HistoryBudget::default();
                HistoryMode::On(
                    HistoryBudget::new(Some(lines), d.max_stored_bytes(), d.max_line_bytes())
                        .map_err(TermError::Budget)?,
                )
            }
            Err(_) => HistoryMode::On(HistoryBudget::default()),
        };
        host.focused = self.focused;
        host.graphics = self.graphics.clone();
        host.default_cursor = self.cursor;
        host.live = HostLive {
            cell_px: self.cell_px,
            clipboard: self.clipboard,
            file_mediums: self.file_mediums,
            colours: self.colours,
        };
        Ok(host)
    }
}

/// `text` as engine host text, or `None` after one warning when the engine refuses it.
fn text_or_warn(what: &str, text: &str) -> Option<HostText> {
    match HostText::new(text) {
        Ok(t) => Some(t),
        Err(e) => {
            log::warn!("{what} {text:?} refused ({e:?}); keeping the default");
            None
        }
    }
}

/// What one [`Term::feed`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FeedReport {
    /// Bytes taken from the front of the input.
    pub consumed: usize,
    /// The request that stopped the feed (a Kitty file read or decode), if any: the rest of the input
    /// waits for its answer.
    pub suspended: Option<RequestId>,
}

/// Reply bytes the engine queued, one entry per reply, ready for the PTY writer.
#[derive(Debug, Default)]
pub struct Replies(Vec<Vec<u8>>);

impl Replies {
    /// The replies in order.
    pub fn iter(&self) -> impl Iterator<Item = &[u8]> + '_ {
        self.0.iter().map(Vec::as_slice)
    }

    /// Number of replies.
    pub fn len(&self) -> usize {
        self.0.len()
    }

    /// Whether there is no reply.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Drops every reply, keeping the outer allocation.
    pub fn clear(&mut self) {
        self.0.clear();
    }
}

/// Receives the requests the host must serve (Kitty file reads and decodes).
///
/// Called under the pane lock, on the parse thread: it must not block and must not take the pane
/// lock (hand the request to another thread and return). While a request is unresolved the input
/// after it waits, so a sink that never answers stalls the pane until [`MAX_PARKED_BYTES`] queue up.
/// Wakes the parse thread; must not block or take the terminal lock.
pub type ResumeSignal = Arc<dyn Fn() + Send + Sync>;

pub type RequestSink = Box<dyn FnMut(RequestId, Request) + Send>;

/// One pane's terminal state. See the module docs.
pub struct Term {
    engine: Engine,
    fx: Effects,
    /// The live host values as the engine has them; patchers change one field and send the whole.
    live: HostLive,
    pwd: Option<PathBuf>,
    sink: Option<RequestSink>,
    warned_unsupervised: bool,
    parked: Option<Parked>,
    /// Called when a change from outside the parse thread ends a suspension (a resize), so the
    /// parse thread feeds the parked input without waiting for more output.
    resume: Option<ResumeSignal>,
    /// Clipboard reads raised and not yet resolved: only their cancels reach the UI (a Kitty request
    /// cancelled by a resize or a reset has no dialog).
    clipboard_reads: Vec<RequestId>,
}

impl fmt::Debug for Term {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Term")
            .field("size", &self.engine.size())
            .field("parked", &self.parked.as_ref().map(|p| p.bytes.len()))
            .finish_non_exhaustive()
    }
}

impl Term {
    /// Builds the engine for `config`.
    ///
    /// # Errors
    ///
    /// [`TermError::Budget`] for an invalid scrollback budget, [`TermError::Host`] for an oversized
    /// grid or cell size.
    pub fn new(config: TermConfig) -> Result<Term, TermError> {
        let host = config.host()?;
        let live = host.live;
        let info = HostInfo::new(host).map_err(TermError::Host)?;
        Ok(Term {
            engine: Engine::new(info, ValidatedLimits::DEFAULT),
            fx: Effects::new(DrainBudget::DEFAULT),
            live,
            pwd: None,
            sink: None,
            warned_unsupervised: false,
            parked: None,
            resume: None,
            clipboard_reads: Vec::new(),
        })
    }

    /// The engine, for readers.
    pub fn engine(&self) -> &Engine {
        &self.engine
    }

    /// The engine, mutable: view scrolling, history snapshots, Kitty ticks.
    pub fn engine_mut(&mut self) -> &mut Engine {
        &mut self.engine
    }

    /// Feeds `bytes`. The engine's own post-feed step freezes rows and enforces the raw-block cap
    /// inside the call; compression and width scans are left to the idle [`maintain`](Self::maintain)
    /// timer, so the lock hold stays near the feed time.
    ///
    /// A DECCOLM width change is applied to the grid before the bytes after it are fed (to the grid
    /// only: the PTY keeps the pane's size), so a size query in the same read sees it. Stops early
    /// only for a suspending request; see [`FeedReport::suspended`].
    pub fn feed(&mut self, bytes: &[u8]) -> FeedReport {
        let mut consumed = 0usize;
        let mut suspended = None;
        while let Some(rest) = bytes.get(consumed..).filter(|r| !r.is_empty()) {
            let fed = self.engine.feed_to_resize(rest, &mut self.fx);
            consumed = consumed.saturating_add(fed.consumed);
            let column_mode = self.fx.resize_is_column_mode();
            if let Some((rows, cols)) = self.fx.take_resize() {
                self.apply_host_resize(rows, cols, column_mode);
            }
            if fed.suspended.is_some() {
                suspended = fed.suspended;
                break;
            }
            if fed.consumed == 0 {
                break;
            }
        }
        FeedReport {
            consumed,
            suspended,
        }
    }

    /// Applies a resize the program asked for when it is a DECCOLM width; XTWINOPS 8 (`CSI 8 ; r ; c t`)
    /// is refused, as libghostty refuses it, even while mode 3 is on.
    fn apply_host_resize(&mut self, rows: u16, cols: u16, column_mode: bool) {
        if !column_mode {
            log::debug!("ignored a program's resize request to {rows}x{cols}");
            return;
        }
        if let Err(e) = self.resize(rows, cols) {
            log::debug!("DECCOLM resize to {cols} columns refused: {e}");
        }
    }

    /// Resizes the grid (not the PTY).
    ///
    /// # Errors
    ///
    /// [`TermError::Resize`] when the grid would exceed the cell cap; nothing changes then.
    pub fn resize(&mut self, rows: u16, cols: u16) -> Result<ResizeReport, TermError> {
        let report = self
            .engine
            .resize(Size { rows, cols }, &mut self.fx)
            .map_err(TermError::Resize)?;
        // A resize cancels the requests that held the input: let the parse thread go on.
        if self.parked.is_some() {
            if let Some(resume) = &self.resume {
                resume();
            }
        }
        Ok(report)
    }

    /// Installs the signal that resumes a parked parse thread when the host (not the program)
    /// ends the suspension.
    pub fn set_resume_signal(&mut self, resume: ResumeSignal) {
        self.resume = Some(resume);
    }

    /// Whether input waits behind an unanswered request.
    pub fn is_parked(&self) -> bool {
        self.parked.is_some()
    }

    /// The pane gained or lost keyboard focus; with mode 1004 the report waits in
    /// [`take_replies`](Self::take_replies).
    pub fn set_focused(&mut self, focused: bool) {
        self.engine.set_focused(focused);
    }

    /// The pane became visible or hidden (mode 2033).
    pub fn set_visible(&mut self, visible: bool) {
        self.engine.set_visible(visible);
    }

    /// Replaces the live host values.
    ///
    /// # Errors
    ///
    /// [`TermError::Host`] for a cell side over the engine's cap; nothing changes then.
    pub fn apply_live(&mut self, live: HostLive) -> Result<(), TermError> {
        self.engine.update_host(live).map_err(TermError::Host)?;
        self.live = live;
        Ok(())
    }

    /// Sets the cell size in device pixels.
    ///
    /// # Errors
    ///
    /// As [`apply_live`](Self::apply_live).
    pub fn set_cell_px(&mut self, cell_px: (u32, u32)) -> Result<(), TermError> {
        self.apply_live(HostLive {
            cell_px,
            ..self.live
        })
    }

    /// Sets the theme colours a reset returns to; colours a program set survive.
    ///
    /// # Errors
    ///
    /// As [`apply_live`](Self::apply_live).
    pub fn set_default_colours(&mut self, colours: DefaultColours) -> Result<(), TermError> {
        self.apply_live(HostLive {
            colours,
            ..self.live
        })
    }

    /// Switches the Kitty file media, keeping every other live value.
    ///
    /// # Errors
    ///
    /// As [`apply_live`](Self::apply_live).
    pub fn set_file_mediums(&mut self, mediums: FileMediums) -> Result<(), TermError> {
        self.apply_live(HostLive {
            file_mediums: mediums,
            ..self.live
        })
    }

    /// Changes what programs may do with the clipboard, keeping every other live value.
    ///
    /// # Errors
    ///
    /// As [`apply_live`](Self::apply_live).
    pub fn set_clipboard(&mut self, policy: ClipboardPolicy) -> Result<(), TermError> {
        self.apply_live(HostLive {
            clipboard: policy,
            ..self.live
        })
    }

    /// Renames the terminfo entry XTGETTCAP reports; a name the engine refuses is logged and the old
    /// one kept.
    pub fn set_terminfo_name(&mut self, name: &str) {
        if let Some(name) = text_or_warn("terminfo name", name) {
            self.engine.set_terminfo_name(name);
        }
    }

    /// Replaces the cursor DECSCUSR 0 returns to (a program's own style stays until it resets it).
    pub fn set_default_cursor(&mut self, cursor: CursorDefault) {
        self.engine.set_default_cursor(cursor);
    }

    /// The title as the program set it: raw, consumers clean it for display.
    pub fn title(&self) -> &str {
        self.engine.title()
    }

    /// The last valid local working directory the shell reported.
    pub fn pwd(&self) -> Option<PathBuf> {
        self.pwd.clone()
    }

    /// Stores (or clears) the working directory after the caller validated the report.
    pub fn set_pwd(&mut self, pwd: Option<&Path>) {
        self.pwd = pwd.map(Path::to_path_buf);
    }

    /// Mode 2026: while set the renderer keeps its last frame.
    pub fn sync_output(&self) -> bool {
        self.engine.sync_output()
    }

    /// Ends a synchronized-output hold that ran too long (the host's 1 s call); the change reaches
    /// the next drain as one `SyncModeChanged`.
    pub fn end_sync_hold(&mut self) {
        self.engine.sync_timeout(&mut self.fx);
    }

    /// One maintenance step within `budget` (the idle timer passes `MaintainBudget::IDLE`).
    pub fn maintain(&mut self, budget: MaintainBudget) -> WorkRemaining {
        self.engine.maintain(budget).work_remaining
    }

    /// What the last maintenance left undone.
    pub fn work_remaining(&self) -> WorkRemaining {
        self.engine.work_remaining()
    }

    /// Moves the queued reply bytes into `out` (replacing its content) and marks them written: call
    /// it once per feed and write every reply, in order.
    pub fn take_replies(&mut self, out: &mut Replies) {
        out.0.clear();
        let mut taken = 0usize;
        for reply in self.engine.replies() {
            taken = taken.saturating_add(reply.len());
            out.0.push(reply.to_vec());
        }
        self.engine.consume_replies(taken);
    }

    /// Appends the effects raised since the last drain to `out`, in the engine's delivery order.
    ///
    /// A request the host must serve (file read, decode) goes to the request sink; with no sink it
    /// is cancelled and one warning is logged, so nothing waits forever. Replies queued behind an
    /// unresolved OSC 52 read (a device attributes or status answer sent after it) wait for its
    /// answer, so the program sees its answers in the order it asked. A DECCOLM width is applied
    /// by [`feed`](Self::feed) and never shows here; any other resize request is dropped.
    pub fn drain_events_into(&mut self, out: &mut Vec<TerminalEvent>) {
        let dropped_before = self.fx.stats().notifications_dropped;
        let effects: Vec<Effect> = self.fx.drain().collect();
        let dropped = self
            .fx
            .stats()
            .notifications_dropped
            .saturating_sub(dropped_before);
        if dropped > 0 {
            log::debug!(
                "dropped {dropped} desktop notifications: the engine keeps the newest per drain"
            );
        }
        for effect in effects {
            match effect {
                Effect::Notify(n) => out.push(TerminalEvent::DesktopNotification {
                    title: n.title.into_owned(),
                    body: n.body.into_owned(),
                }),
                Effect::Request(
                    id,
                    Request::ClipboardRead {
                        location,
                        terminator,
                    },
                ) => {
                    self.clipboard_reads.push(id);
                    out.push(TerminalEvent::ClipboardRead(clipboard_read(
                        id, location, terminator,
                    )));
                }
                Effect::Request(id, request) => self.serve_or_cancel(id, request),
                Effect::RequestCancelled(id) => {
                    if self.forget_clipboard_read(id) {
                        out.push(TerminalEvent::ClipboardReadCancelled(id));
                    }
                }
                Effect::Bell => out.push(TerminalEvent::Bell),
                Effect::Title(title) => out.push(TerminalEvent::TitleChanged(title)),
                Effect::Pwd(raw) => out.push(TerminalEvent::PwdReported(raw)),
                Effect::Progress(p) => out.push(TerminalEvent::Progress(p)),
                Effect::ClipboardWrite(w) => out.push(TerminalEvent::ClipboardWrite(w)),
                Effect::Resize { rows, cols } => {
                    log::debug!("dropped a program's resize request to {rows}x{cols}");
                }
                Effect::SyncModeChanged => out.push(TerminalEvent::SyncModeChanged),
            }
        }
    }

    /// Drops `id` from the unresolved clipboard reads; whether it was one.
    fn forget_clipboard_read(&mut self, id: RequestId) -> bool {
        let before = self.clipboard_reads.len();
        self.clipboard_reads.retain(|r| *r != id);
        self.clipboard_reads.len() != before
    }

    /// Hands a suspending request to the sink, or cancels it when nothing serves requests.
    fn serve_or_cancel(&mut self, id: RequestId, request: Request) {
        if !self.engine.outstanding().any(|o| o == id) {
            return; // Resolved since it was raised (cancelled by a resize, a reset or the host).
        }
        match self.sink.as_mut() {
            Some(sink) => sink(id, request),
            None => self.cancel_unserved(id),
        }
    }

    /// Cancels a request nothing serves, logging the first one of the pane.
    pub fn cancel_unserved(&mut self, id: RequestId) {
        if !std::mem::replace(&mut self.warned_unsupervised, true) {
            log::warn!(
                "a program sent a Kitty file or decode request and nothing serves it: cancelled"
            );
        }
        self.engine.cancel(id, &mut self.fx);
    }

    /// Whether a request sink is installed (the parse thread then parks input at a suspension instead
    /// of cancelling).
    pub fn has_request_sink(&self) -> bool {
        self.sink.is_some()
    }

    /// Installs the receiver of the requests the host must serve (the pane's Kitty file handler).
    /// See [`RequestSink`] for what it may do.
    pub fn set_request_sink(&mut self, sink: RequestSink) {
        self.sink = Some(sink);
    }

    /// Resolves request `id`; `false` for an unknown id or an answer of the wrong kind (which
    /// cancels the request).
    pub fn answer(&mut self, id: RequestId, answer: Answer) -> bool {
        let done = self.engine.answer(id, answer, &mut self.fx);
        if done {
            self.forget_clipboard_read(id);
        }
        done
    }

    /// Answers a clipboard read with the approved contents, or the empty answer for `None`.
    pub fn answer_clipboard(&mut self, id: RequestId, contents: Option<ClipboardContents>) -> bool {
        self.answer(id, Answer::Clipboard(contents))
    }

    /// Resolves `id` with the empty answer and tells the host to close its dialog.
    pub fn cancel_request(&mut self, id: RequestId) -> bool {
        self.engine.cancel(id, &mut self.fx)
    }

    /// Keeps the input a suspension on `on` left unconsumed; appends when something is already
    /// parked, so byte order holds.
    pub fn park(&mut self, rest: &[u8], on: RequestId) {
        match self.parked.as_mut() {
            Some(parked) => {
                parked.bytes.extend_from_slice(rest);
                parked.on = on;
            }
            None => {
                self.parked = Some(Parked {
                    bytes: rest.to_vec(),
                    on,
                });
            }
        }
    }

    /// The parked input, to be fed before anything newer.
    pub fn take_parked(&mut self) -> Option<Parked> {
        self.parked.take()
    }

    /// Puts back what [`take_parked`](Self::take_parked) returned, minus what was fed meanwhile.
    pub fn restore_parked(&mut self, parked: Parked) {
        self.parked = Some(parked);
    }
}

/// The clipboard read the main thread must ask the user about.
fn clipboard_read(
    id: RequestId,
    location: ClipboardLocation,
    terminator: Terminator,
) -> PendingClipboardRead {
    PendingClipboardRead {
        id,
        location,
        terminator,
    }
}
