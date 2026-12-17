//! The state every apply may touch, and the rules that resolve, cancel and reset around it.

use std::cell::RefCell;

use super::getters::MouseValue;
use super::graphics::Graphics;
use super::host::{HostInfo, HostLive};
use super::streams::{with_host, QueueSink};
use crate::clipboard::{ClipboardPolicy, ClipboardStreams};
use crate::effects::{
    Answer, Da1, Effects, ProgressState, Reply, ReplyQueue, RequestId, RequestKind, RequestTable,
    Resolution, Taken,
};
use crate::engine::feed::Answered;
use crate::engine::modes::Mode;
use crate::engine::print::RepBucket;
use crate::engine::reports::HostFacts;
use crate::engine::reset;
use crate::engine::resize::ResizePolicy;
use crate::engine::state::{Term, TermConfig};
use crate::graphics::request::Step;
use crate::graphics::response::KittyResponse;
use crate::graphics::store::port::AnchorEvent;
use crate::parser::StreamKind;
use crate::storage::batch::{MaintainBudget, WorkRemaining};
use crate::storage::{ScreenKey, ScreenSet, SizeError, ViewTop};

/// Counters of the wiring itself, never reset.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct WiringStats {
    /// Stream stops with no suspending request outstanding, turned into `Continue`.
    pub spurious_stops: u64,
    /// Answers for an id that is not outstanding.
    pub answers_unknown: u64,
    /// Answers of the wrong kind: the request was cancelled instead.
    pub answers_mismatched: u64,
    /// Events handed to the decoder (text bypasses it).
    pub decoded: u64,
    /// Kitty streams skipped because graphics are off.
    pub graphics_off_skips: u64,
    /// Calls of the post-feed maintenance (the host's timer calls are not counted).
    pub maintains: u64,
}

/// DA1 lists clipboard support (feature 52) only while writes are allowed, whatever the host configured.
pub(crate) fn da1_for(da1: Da1, policy: ClipboardPolicy) -> Da1 {
    let codes: Vec<u8> = da1
        .features()
        .filter(|&code| code != 52 || policy.advertises_osc52())
        .collect();
    Da1::new(da1.level, &codes)
}

fn bump(counter: &mut u64) {
    *counter = counter.saturating_add(1);
}

/// Everything an apply reads and writes besides the parser and the decoder.
pub(crate) struct Machine {
    /// The table hash seed this machine was built with.
    pub(crate) seed: std::num::NonZeroU64,
    pub(crate) term: Term,
    pub(crate) screens: ScreenSet,
    pub(crate) cfg: TermConfig,
    pub(crate) queue: ReplyQueue,
    pub(crate) table: RequestTable,
    pub(crate) clipboard: ClipboardStreams,
    pub(crate) policy: ClipboardPolicy,
    pub(crate) stats: WiringStats,
    pub(crate) facts: HostFacts,
    /// The DA1 attributes the host configured, before the clipboard policy trims feature 52.
    pub(crate) host_da1: Da1,
    pub(crate) live: HostLive,
    pub(crate) resize: ResizePolicy,
    pub(crate) mouse: MouseValue,
    /// What the next REP may still cost.
    pub(crate) rep: RepBucket,
    pub(crate) view: ViewTop,
    /// Block cache of the view reads, built by the first `scroll_view` (1 MiB).
    pub(crate) view_cache: Option<crate::storage::BlockCache>,
    /// Row counts of the unsealed tail at the grid's width, shared by every wheel tick.
    pub(crate) tail: crate::readers::view::TailCount,
    /// `Screen::lines` calls `scroll_view` made (tests: the wheel must not copy the tail).
    #[cfg(test)]
    pub(crate) view_tail_copies: u32,
    pub(crate) graphics: Graphics,
    /// The kind of the stream in progress, `None` between streams.
    pub(crate) route: Option<StreamKind>,
    /// One buffer per screen for anchor events, kept to avoid an allocation per call.
    pub(crate) anchor_scratch: [Vec<AnchorEvent>; 2],
    /// What the last maintenance left undone.
    pub(crate) work: WorkRemaining,
}

impl Machine {
    pub(crate) fn new(
        info: &HostInfo,
        reply_cap: usize,
        max_reads: u8,
    ) -> Result<Machine, SizeError> {
        let c = &info.0;
        let term_cfg = TermConfig {
            size: c.size,
            mode_defaults: c.mode_defaults,
            cursor: c.default_cursor,
            colours: c.live.colours,
        };
        let mut screens = ScreenSet::new(c.size, c.tables, c.seed.get())?;
        screens
            .get_mut(ScreenKey::Primary)
            .set_history_mode(c.history);
        let mut facts = HostFacts::new(c.xtversion.clone(), c.answerback.clone(), &c.terminfo_name);
        facts.da1 = da1_for(c.da1, c.live.clipboard);
        facts.da2_firmware = c.da2_firmware;
        facts.da3_unit_id = c.da3_unit_id;
        facts.scheme = c.scheme;
        facts.visible = c.visible;
        facts.focused = c.focused;
        facts.cell_px = c.live.cell_px;
        let mut graphics = match &c.graphics {
            Some(cfg) => Graphics::new(cfg.clone(), c.live.file_mediums),
            None => Graphics::off(),
        };
        graphics.cell_px = c.live.cell_px;
        graphics.mediums = c.live.file_mediums;
        Ok(Machine {
            seed: c.seed,
            term: Term::new(&term_cfg),
            screens,
            cfg: term_cfg,
            queue: ReplyQueue::new(reply_cap),
            table: RequestTable::new(max_reads),
            clipboard: ClipboardStreams::new(),
            policy: c.live.clipboard,
            stats: WiringStats::default(),
            facts,
            host_da1: c.da1,
            live: c.live,
            resize: ResizePolicy {
                pull_history: c.resize_pull_history,
            },
            mouse: MouseValue::default(),
            rep: RepBucket::new(),
            view: ViewTop::Follow,
            view_cache: None,
            tail: crate::readers::view::TailCount::default(),
            #[cfg(test)]
            view_tail_copies: 0,
            graphics,
            route: None,
            anchor_scratch: [Vec::new(), Vec::new()],
            work: WorkRemaining::NONE,
        })
    }

    /// The only reply path for an apply: a full queue counts the drop in its own stats.
    #[inline]
    pub(crate) fn reply(&mut self, reply: Reply<'_>) {
        let _ = self.queue.push_reply(reply);
    }

    pub(crate) fn sync_output(&self) -> bool {
        self.term.modes.get(Mode::SyncOutput)
    }

    /// Post-feed maintenance, once per `feed` call (never inside the loop).
    pub(crate) fn after_feed(&mut self, consumed: usize) {
        bump(&mut self.stats.maintains);
        let report = self.screens.maintain(MaintainBudget {
            fed_bytes: u32::try_from(consumed).unwrap_or(u32::MAX),
            compress_bytes: 0,
            width_scan_bytes: 0,
        });
        self.work = report.work_remaining;
    }

    /// Resolves `id`; see `Engine::answer`.
    pub(crate) fn answer(&mut self, id: RequestId, answer: Answer, fx: &mut Effects) -> bool {
        let Some(taken) = self.table.take(id) else {
            bump(&mut self.stats.answers_unknown);
            return false;
        };
        if !taken.kind.accepts(&answer) {
            bump(&mut self.stats.answers_mismatched);
            drop(answer);
            self.finish_cancel(id, taken, fx);
            return false;
        }
        match answer {
            Answer::Clipboard(body) => {
                self.queue.resolve(taken.slot, Resolution::Clipboard(body));
            }
            other => match self.kitty_answer(id, other, fx) {
                Answered::Done(response) => {
                    self.queue.resolve(taken.slot, Resolution::Kitty(response));
                }
                Answered::Chained => {}
            },
        }
        self.table.settle();
        true
    }

    /// Delivers a file or decode answer to the active screen's loader.
    pub(crate) fn kitty_answer(
        &mut self,
        id: RequestId,
        answer: Answer,
        fx: &mut Effects,
    ) -> Answered {
        let Machine {
            term,
            screens,
            queue,
            table,
            graphics,
            ..
        } = self;
        let (screen, inactive, tables) = screens.split_pair();
        let queue = RefCell::new(&mut *queue);
        let mut sink = QueueSink {
            effects: fx,
            queue: &queue,
            table,
        };
        let step = with_host(
            graphics,
            term,
            screen,
            inactive,
            tables,
            |host, _| match answer {
                Answer::File(a) => host.answer_file(id, a, &mut sink),
                Answer::Decode(a) => host.answer_decode(id, a, &mut sink),
                Answer::Clipboard(_) => Step::Resolved(None),
            },
        );
        match step {
            Some(Step::Suspended(_)) => Answered::Chained,
            Some(Step::Resolved(response)) => Answered::Done(response),
            Some(Step::More) | None => Answered::Done(None),
        }
    }

    /// The typed reply of the active screen's cancelled loader step, `None` when quiet.
    pub(crate) fn kitty_cancelled(&mut self) -> Option<KittyResponse> {
        let key = self.term.active;
        self.graphics
            .states
            .get_mut(super::graphics::slot(key))
            .and_then(Option::as_mut)
            .and_then(|state| state.cancel_pending())
            .flatten()
    }

    /// Resolves `id` as cancelled and tells the host.
    pub(crate) fn cancel(&mut self, id: RequestId, fx: &mut Effects) -> bool {
        let Some(taken) = self.table.take(id) else {
            return false;
        };
        self.finish_cancel(id, taken, fx);
        true
    }

    fn finish_cancel(&mut self, id: RequestId, taken: Taken, fx: &mut Effects) {
        let resolution = match taken.kind {
            RequestKind::ClipboardRead { .. } => Resolution::Empty,
            RequestKind::ReadFile | RequestKind::Decode => {
                Resolution::Kitty(self.kitty_cancelled())
            }
        };
        self.queue.resolve(taken.slot, resolution);
        self.table.settle();
        fx.push_cancelled(id);
    }

    /// Cancels every outstanding request, oldest first.
    pub(crate) fn cancel_all(&mut self, fx: &mut Effects) {
        let ids: Vec<RequestId> = self.table.outstanding().collect();
        for id in ids {
            self.cancel(id, fx);
        }
    }

    /// RIS: requests, terminal state, both screens, the history, graphics and the mouse value.
    pub(crate) fn ris(&mut self, fx: &mut Effects) {
        self.cancel_all(fx);
        self.clipboard.reset();
        self.route = None;
        let report = reset::ris(&mut self.term, &self.cfg);
        self.graphics.reset(&mut self.screens);
        self.screens.reset();
        self.screens.switch_to(ScreenKey::Primary);
        self.mouse.clear();
        self.view = ViewTop::Follow;
        if report.sync_changed {
            fx.mark_sync_changed();
        }
        if report.title_cleared {
            fx.set_title(String::new());
        }
        if report.pwd_cleared {
            fx.set_pwd(Vec::new());
        }
        if report.progress_removed {
            fx.set_progress(ProgressState::Remove);
        }
    }

    /// A resize cancels the suspending request and ends a synchronized-output hold.
    pub(crate) fn on_resize(&mut self, fx: &mut Effects) {
        if let Some(id) = self.table.suspended() {
            self.cancel(id, fx);
        }
        self.sync_timeout(fx);
    }

    /// Resets mode 2026; the bit is set only when it was on.
    pub(crate) fn sync_timeout(&mut self, fx: &mut Effects) {
        if self.term.modes.set(Mode::SyncOutput, false) {
            fx.mark_sync_changed();
        }
    }
}
