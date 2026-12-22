//! `Engine::feed`: one loop from parser events to the real handlers. Text goes to the printer before the
//! decoder; hot arms run over one `Ctx` per loop turn; the four arms that need the whole `ScreenSet` (alternate
//! switch, DECCOLM, RIS, DECALN) set a sticky stop and run between two `parser.feed` calls.

use std::cell::RefCell;

use crate::clipboard::{ClipboardCx, ClipboardPolicy, ClipboardStreams, QueueHost};
use crate::effects::{Effects, Notification, ProgressState, Reply, ReplyQueue, RequestTable};
use crate::engine::facade::getters::MouseValue;
use crate::engine::facade::streams::{push_kitty, with_host, QueueSink};
use crate::engine::facade::{Engine, Machine, WiringStats};
use crate::engine::feed::Fed;
use crate::engine::modes::{apply_op, FollowUp, Mode, ModeHost};
use crate::engine::print::{print_event, RepBucket};
use crate::engine::reports::{self, HostFacts, ReplyOut};
use crate::engine::screens::ModeFollower;
use crate::engine::scroll::{self, Ctx};
use crate::engine::state::Term;
use crate::engine::{colours, cursor, edit, erase, meta, pen, region, reset, tabs};
use crate::graphics::streams::ApcCx;
use crate::parser::count;
use crate::parser::{
    Action, Csi, CursorOp, Decoder, EditOp, Event, Flow, ModeOp, ModeVerb, ResetKind, SgrParams,
    Sink, StreamEvent, StreamKind, TabMove, WindowOp, MAX_PARAMS,
};
use crate::storage::{Screen, MAX_GRID_CELLS};

/// Why the loop left `parser.feed` early.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Stop {
    /// Input consumed.
    None,
    /// A suspending request is outstanding.
    Suspend,
    /// A cold arm must run with `&mut Machine`, then the loop resumes.
    Cold(Cold),
}

/// A mode list owned by the stop, so it outlives the parser's buffers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ModeColdOp {
    verb: ModeVerb,
    ansi: bool,
    len: u8,
    modes: [u16; MAX_PARAMS],
}

impl ModeColdOp {
    fn of(op: &ModeOp<'_>) -> ModeColdOp {
        let mut modes = [0u16; MAX_PARAMS];
        let n = op.modes.len().min(MAX_PARAMS);
        for (slot, &m) in modes.iter_mut().zip(op.modes.iter()) {
            *slot = m;
        }
        ModeColdOp {
            verb: op.op,
            ansi: op.ansi,
            len: u8::try_from(n).unwrap_or(u8::MAX),
            modes,
        }
    }

    /// The op again, borrowing the stored list.
    pub(crate) fn as_op(&self) -> ModeOp<'_> {
        ModeOp {
            op: self.verb,
            ansi: self.ansi,
            modes: self.modes.get(..usize::from(self.len)).unwrap_or(&[]),
        }
    }
}

/// Arms that need more than `Ctx`; only four exist.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Cold {
    /// Alternate screen or DECCOLM: the mode op is re-applied with the whole `ScreenSet`.
    Mode(ModeColdOp),
    /// RIS.
    Ris,
    /// DECALN.
    Decaln,
}

/// Whether any listed mode changes screens or the width (47, 1047, 1049, DECCOLM).
pub(crate) fn needs_screens(op: &ModeOp<'_>) -> bool {
    !op.ansi
        && op.modes.iter().any(|&n| {
            matches!(
                Mode::from_number(false, n),
                Some(
                    Mode::AltScreenLegacy
                        | Mode::AltScreen
                        | Mode::AltScreenSaveCursor
                        | Mode::Column132
                )
            )
        })
}

/// The follow-ups a mode op can have without `ScreenSet`: the reports and the sync mark.
struct HotHost<'a> {
    facts: &'a HostFacts,
    out: &'a mut ReplyQueue,
    fx: &'a mut Effects,
}

impl ModeHost for HotHost<'_> {
    fn follow_up(&mut self, term: &mut Term, up: FollowUp) {
        match up {
            FollowUp::SyncChanged(_) => self.fx.mark_sync_changed(),
            FollowUp::SizeReports(true) => reports::size_report_2048(term, self.facts, self.out),
            FollowUp::Notifications {
                mode: Mode::ReportVisibility,
                on: true,
            } => self.out.reply(Reply::Visibility(self.facts.visible)),
            FollowUp::FocusEnabled => self.out.reply(Reply::Focus {
                gained: self.facts.focused,
            }),
            FollowUp::SizeReports(false) | FollowUp::Notifications { .. } => {}
            FollowUp::Column132(_) | FollowUp::AltScreen { .. } => {
                debug_assert!(false, "a screen-changing mode op runs cold");
            }
        }
    }
}

/// The machine fields an apply touches besides `Ctx`.
pub(crate) struct Rest<'a> {
    pub(crate) queue: &'a mut ReplyQueue,
    pub(crate) table: &'a mut RequestTable,
    pub(crate) clipboard: &'a mut ClipboardStreams,
    pub(crate) policy: &'a ClipboardPolicy,
    pub(crate) stats: &'a mut WiringStats,
    pub(crate) facts: &'a HostFacts,
    pub(crate) mouse: &'a mut MouseValue,
    pub(crate) route: &'a mut Option<StreamKind>,
}

// Tests set it to run the same bytes through the decoder, which is the reference for `hot_csi`.
#[cfg(test)]
thread_local! {
    pub(crate) static HOT_CSI_OFF: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Joins the parser's events to the handlers; lives for one loop turn.
pub(crate) struct ApplySink<'a> {
    pub(crate) cx: Ctx<'a>,
    pub(crate) inactive: &'a mut Screen,
    pub(crate) decoder: &'a mut Decoder,
    pub(crate) rest: Rest<'a>,
    pub(crate) fx: &'a mut Effects,
    pub(crate) rep: &'a mut RepBucket,
    pub(crate) stop: Stop,
}

impl Sink for ApplySink<'_> {
    #[inline]
    fn event(&mut self, event: Event<'_>) -> Flow {
        if let Event::Text(text) = event {
            print_event(&mut self.cx, text);
            return Flow::Continue;
        }
        if let Event::Csi(csi) = &event {
            if self.hot_csi(csi) {
                return Flow::Continue;
            }
        }
        let Some(action) = self.decoded(event) else {
            return Flow::Continue;
        };
        self.apply(action)
    }
}

impl ApplySink<'_> {
    /// The two sequences of a cursor-addressed or coloured screen, CUP and SGR, applied straight from the
    /// parser's event: what the registry rows and `apply` would do, without the action in between.
    ///
    /// Only the plain shape (no private marker, no intermediate, and for CUP at most two parameters) is taken;
    /// every other shape, including a malformed one the decoder counts, returns `false` untouched.
    #[inline]
    fn hot_csi(&mut self, csi: &Csi<'_>) -> bool {
        #[cfg(test)]
        if HOT_CSI_OFF.with(std::cell::Cell::get) {
            return false;
        }
        if csi.leader.is_some() || !csi.intermediates.is_empty() {
            return false;
        }
        match csi.final_byte {
            b'H' if csi.params.len() <= 2 => {
                self.count_decoded();
                let (row, col) = (count(csi.params, 0), count(csi.params, 1));
                cursor::apply_move(
                    self.cx.term,
                    &*self.cx.screen,
                    CursorOp::Position { row, col },
                );
                true
            }
            b'm' => {
                self.count_decoded();
                pen::apply_sgr(self.cx.term, SgrParams::new(csi.params, csi.colons));
                true
            }
            _ => false,
        }
    }

    #[inline]
    fn count_decoded(&mut self) {
        let stats = &mut *self.rest.stats;
        stats.decoded = stats.decoded.saturating_add(1);
    }

    /// The one function that changes when the decoder returns `Action::Dropped`.
    #[inline]
    fn decoded<'e>(&mut self, event: Event<'e>) -> Option<Action<'e>> {
        self.count_decoded();
        self.decoder.decode(event)
    }

    #[inline]
    fn apply(&mut self, action: Action<'_>) -> Flow {
        let cx = &mut self.cx;
        match action {
            Action::Print(text) => print_event(cx, text),
            Action::Backspace => cursor::apply_move(cx.term, &*cx.screen, CursorOp::Back(1)),
            Action::CarriageReturn => cursor::carriage_return(cx.term),
            Action::LineFeed => scroll::linefeed(cx),
            Action::Tab(TabMove::Forward(n)) => tabs::ht(cx.term, n),
            Action::Tab(TabMove::Back(n)) => tabs::cbt(cx.term, n),
            Action::Cursor(CursorOp::Index) => scroll::index(cx),
            Action::Cursor(CursorOp::NextLineEsc) => scroll::next_line(cx),
            Action::Cursor(CursorOp::ReverseIndex) => scroll::reverse_index(cx),
            Action::Cursor(CursorOp::BackIndex) => scroll::back_index(cx),
            Action::Cursor(CursorOp::ForwardIndex) => scroll::forward_index(cx),
            Action::Cursor(op) => cursor::apply_move(cx.term, &*cx.screen, op),
            Action::Erase(op) => erase::erase(cx, op),
            Action::Edit(EditOp::InsertChars(n)) => edit::insert_chars(cx, n),
            Action::Edit(EditOp::DeleteChars(n)) => edit::delete_chars(cx, n),
            Action::Edit(EditOp::InsertLines(n)) => edit::insert_lines(cx, n),
            Action::Edit(EditOp::DeleteLines(n)) => edit::delete_lines(cx, n),
            Action::Edit(EditOp::InsertColumns(n)) => edit::insert_columns(cx, n),
            Action::Edit(EditOp::DeleteColumns(n)) => edit::delete_columns(cx, n),
            Action::Edit(EditOp::Repeat(n)) => self.rep.repeat(cx, n),
            Action::Scroll(op) => scroll::scroll(cx, op),
            Action::Sgr(params) => pen::apply_sgr(cx.term, params),
            Action::Protection(op) => pen::apply_protection(cx.term, op),
            Action::TabStop(op) => tabs::apply_tab_stop_op(cx.term, op),
            Action::Margins(op) if !region::apply_margins(cx.term, op) => cursor::save(cx.term),
            Action::Margins(_) => {}
            Action::Charset(op) => cx.term.screen_state_mut().charsets.apply(op),
            Action::ShiftOut => cx.term.screen_state_mut().charsets.shift_out(),
            Action::ShiftIn => cx.term.screen_state_mut().charsets.shift_in(),
            Action::SaveCursor => cursor::save(cx.term),
            Action::RestoreCursor => cursor::restore(cx.term),
            Action::CursorStyle(op) => cursor::apply_cursor_style(cx.term, op),
            Action::StatusDisplay(s) => cx.term.status_display = s,
            Action::Reset(ResetKind::Soft) => reset::decstr(cx.term),
            Action::Mode(op) => {
                self.rest.mouse.observe(&op, &cx.term.modes);
                if needs_screens(&op) {
                    self.stop = Stop::Cold(Cold::Mode(ModeColdOp::of(&op)));
                    return Flow::Stop;
                }
                let mut host = HotHost {
                    facts: self.rest.facts,
                    out: &mut *self.rest.queue,
                    fx: &mut *self.fx,
                };
                apply_op(cx.term, op, &mut host);
            }
            Action::Reset(ResetKind::Full) => {
                self.stop = Stop::Cold(Cold::Ris);
                return Flow::Stop;
            }
            Action::ScreenAlignment => {
                self.stop = Stop::Cold(Cold::Decaln);
                return Flow::Stop;
            }
            Action::Stream(event) => return self.stream(event),
            other => self.cold_arms(other),
        }
        Flow::Continue
    }

    /// Everything that is not a hot print, move, erase, edit or scroll; kept out of line so the loop stays small.
    #[cold]
    #[inline(never)]
    fn cold_arms(&mut self, action: Action<'_>) {
        let term = &mut *self.cx.term;
        match action {
            Action::Bell => self.fx.ring_bell(),
            Action::Enquiry => reports::enquiry(self.rest.facts, &mut *self.rest.queue),
            Action::Query(q) => reports::query(&*term, self.rest.facts, &mut *self.rest.queue, q),
            Action::KittyKeyboard(op) => {
                reports::kitty_keyboard(term, &mut *self.rest.queue, op);
            }
            Action::Colour(op) => colours::apply(term, op, &mut *self.rest.queue),
            Action::Title(t) => meta::set_title(term, self.fx, t),
            Action::Pwd(p) => meta::set_pwd(term, self.fx, p),
            Action::Window(op @ (WindowOp::TitlePush | WindowOp::TitlePop)) => {
                meta::window_title(term, self.fx, op);
            }
            Action::Window(WindowOp::ResizeChars { rows, cols }) => {
                let (rows, cols) = clamp_resize(term.size.rows, term.size.cols, rows, cols);
                self.fx.set_resize(rows, cols);
            }
            Action::Notify(n) => {
                let _ = self.fx.push_notification(Notification {
                    title: n.title.into_owned().into(),
                    body: n.body.into_owned().into(),
                });
            }
            Action::Progress(p) => {
                term.progress_shown = !matches!(p, ProgressState::Remove);
                self.fx.set_progress(p);
            }
            Action::Hyperlink(link) => meta::hyperlink(&mut self.cx, link),
            Action::Prompt(mark) => meta::prompt(&mut self.cx, mark),
            Action::Keypad { application } => {
                term.modes.set(Mode::KeypadKeys, application);
            }
            Action::ModifyOtherKeys(level) => term.modify_other_keys_2 = level == Some(2),
            // libghostty ignores XTSHIFTESCAPE.
            Action::MouseShiftCapture(_) => {}
            Action::Print(_)
            | Action::Backspace
            | Action::LineFeed
            | Action::CarriageReturn
            | Action::ShiftOut
            | Action::ShiftIn
            | Action::Tab(_)
            | Action::Cursor(_)
            | Action::Erase(_)
            | Action::Edit(_)
            | Action::Scroll(_)
            | Action::TabStop(_)
            | Action::Margins(_)
            | Action::Mode(_)
            | Action::Charset(_)
            | Action::SaveCursor
            | Action::RestoreCursor
            | Action::Sgr(_)
            | Action::CursorStyle(_)
            | Action::Protection(_)
            | Action::StatusDisplay(_)
            | Action::Reset(_)
            | Action::ScreenAlignment
            | Action::Stream(_) => debug_assert!(false, "a hot arm reached the cold arms"),
        }
    }

    /// Routes a stream event by its kind; a Kitty event never reaches the clipboard machine and the reverse.
    fn stream(&mut self, event: StreamEvent<'_>) -> Flow {
        let kind = match event {
            StreamEvent::Begin(kind) => {
                *self.rest.route = Some(kind);
                kind
            }
            _ => match *self.rest.route {
                Some(kind) => kind,
                None => return Flow::Continue,
            },
        };
        let flow = match kind {
            StreamKind::ApcKitty => self.kitty(event),
            StreamKind::Osc52 | StreamKind::Osc1337 | StreamKind::Osc5522 => self.clipboard(event),
        };
        if flow == Flow::AbortStream || matches!(event, StreamEvent::End(_) | StreamEvent::Abort(_))
        {
            *self.rest.route = None;
        }
        match flow {
            Flow::Stop if self.rest.table.suspended().is_some() => {
                self.stop = Stop::Suspend;
                Flow::Stop
            }
            Flow::Stop => {
                let stats = &mut *self.rest.stats;
                stats.spurious_stops = stats.spurious_stops.saturating_add(1);
                Flow::Continue
            }
            flow => flow,
        }
    }

    fn clipboard(&mut self, event: StreamEvent<'_>) -> Flow {
        let mut host = QueueHost {
            effects: &mut *self.fx,
            queue: &mut *self.rest.queue,
            table: &mut *self.rest.table,
        };
        let mut cx = ClipboardCx {
            policy: self.rest.policy,
            host: &mut host,
        };
        self.rest.clipboard.event(event, &mut cx)
    }

    fn kitty(&mut self, event: StreamEvent<'_>) -> Flow {
        let Ctx {
            term,
            screen,
            tables,
            hook,
        } = &mut self.cx;
        let Some(graphics) = hook.graphics().filter(|g| g.is_on()) else {
            if matches!(event, StreamEvent::Begin(_)) {
                let stats = &mut *self.rest.stats;
                stats.graphics_off_skips = stats.graphics_off_skips.saturating_add(1);
            }
            return Flow::AbortStream;
        };
        let queue = RefCell::new(&mut *self.rest.queue);
        let mut sink = QueueSink {
            effects: &mut *self.fx,
            queue: &queue,
            table: &mut *self.rest.table,
        };
        let mut reply = |response| push_kitty(&queue, response);
        with_host(
            graphics,
            term,
            screen,
            &mut *self.inactive,
            tables,
            |host, streams| {
                let mut cx = ApcCx {
                    host,
                    requests: &mut sink,
                    reply: &mut reply,
                };
                streams.apc_event(event, &mut cx)
            },
        )
        .unwrap_or(Flow::AbortStream)
    }
}

/// XTWINOPS 8: 0 keeps that side; each side is at least 1 and the product stays under the cell cap
/// (columns give way), so the host is never asked for a grid it must refuse.
fn clamp_resize(cur_rows: u16, cur_cols: u16, rows: u16, cols: u16) -> (u16, u16) {
    let rows = if rows == 0 { cur_rows } else { rows }.max(1);
    let cols = if cols == 0 { cur_cols } else { cols }.max(1);
    // `rows` is at least 1 above.
    let cap = MAX_GRID_CELLS
        .checked_div(u64::from(rows))
        .unwrap_or(u64::MAX);
    let cols = u16::try_from(u64::from(cols).min(cap))
        .unwrap_or(u16::MAX)
        .max(1);
    (rows, cols)
}

impl Engine {
    /// Feeds PTY bytes. Any length is correct. Returns early only for a suspending request
    /// (a Kitty file read or decode); synchronized output never stops it.
    pub fn feed(&mut self, bytes: &[u8], fx: &mut Effects) -> Fed {
        self.feed_with(bytes, fx, false)
    }

    /// Like [`feed`](Self::feed), but returns right after a column-mode switch (DECCOLM) that asked the
    /// host for a new width, with `consumed` short of the input; read the request with
    /// [`Effects::take_resize`] and feed the rest after resizing, so a later size query sees the new grid.
    pub fn feed_to_resize(&mut self, bytes: &[u8], fx: &mut Effects) -> Fed {
        self.feed_with(bytes, fx, true)
    }

    /// The loop behind [`Engine::feed`]; `stop_at_resize` ends it after a cold arm left a resize pending.
    pub(crate) fn feed_with(
        &mut self,
        bytes: &[u8],
        fx: &mut Effects,
        stop_at_resize: bool,
    ) -> Fed {
        if let Some(id) = self.m.table.suspended() {
            return Fed {
                consumed: 0,
                suspended: Some(id),
            };
        }
        self.m
            .graphics
            .on_feed_bytes(u64::try_from(bytes.len()).unwrap_or(u64::MAX));
        let mut done = 0usize;
        loop {
            let rest_bytes = bytes.get(done..).unwrap_or(&[]);
            let Machine {
                term,
                screens,
                queue,
                table,
                clipboard,
                policy,
                stats,
                graphics,
                facts,
                mouse,
                route,
                rep,
                ..
            } = &mut self.m;
            let (screen, inactive, tables) = screens.split_pair();
            let mut sink = ApplySink {
                cx: Ctx {
                    term,
                    screen,
                    tables,
                    hook: graphics,
                },
                inactive,
                decoder: &mut self.decoder,
                rest: Rest {
                    queue,
                    table,
                    clipboard,
                    policy,
                    stats,
                    facts,
                    mouse,
                    route,
                },
                fx,
                rep,
                stop: Stop::None,
            };
            done = done.saturating_add(self.parser.feed(rest_bytes, &self.limits, &mut sink));
            let stop = sink.stop;
            match stop {
                Stop::None | Stop::Suspend => break,
                Stop::Cold(op) => self.cold(op, fx),
            }
            if stop_at_resize && fx.resize_pending() {
                break;
            }
            if done >= bytes.len() {
                break;
            }
        }
        self.m.graphics.on_feed_unconsumed(
            u64::try_from(bytes.len().saturating_sub(done)).unwrap_or(u64::MAX),
        );
        self.m.after_feed(done);
        Fed {
            consumed: done,
            suspended: self.m.table.suspended(),
        }
    }

    /// Runs one cold arm with the whole machine; the caller rebuilds its `Ctx` afterwards.
    #[cold]
    #[inline(never)]
    fn cold(&mut self, op: Cold, fx: &mut Effects) {
        match op {
            Cold::Ris => self.m.ris(fx),
            Cold::Decaln => reset::decaln(&mut self.m.term, &mut self.m.screens),
            Cold::Mode(op) => {
                let before = self.m.term.active;
                let Machine {
                    term,
                    screens,
                    graphics,
                    facts,
                    queue,
                    ..
                } = &mut self.m;
                let mut host = ModeFollower {
                    screens,
                    hook: graphics,
                    facts,
                    out: queue,
                    fx,
                };
                apply_op(term, op.as_op(), &mut host);
                if self.m.term.active != before {
                    self.m.release_view();
                }
            }
        }
        debug_assert!(self.m.screens.active_key() == self.m.term.active);
    }
}
