//! The `Engine`: the parser, the decoder and the machine behind one owner. The feed loop is in `apply`;
//! the host calls, getters and storage passthrough are in the submodules.

mod calls;
mod checksum;
pub(crate) mod getters;
pub(crate) mod graphics;
mod history;
pub mod host;
mod machine;
pub(crate) mod port;
mod seed;
pub(crate) mod streams;
#[cfg(test)]
pub(crate) mod tests;
mod view;
mod walk;

pub use checksum::{ChecksumFlags, Rect};
pub(crate) use graphics::Graphics;
pub use history::{ScreenAnchorEvent, ScrolledBy, ViewScroll};
pub use host::{HostConfig, HostError, HostInfo, HostLive};
pub(crate) use machine::Machine;
pub use machine::WiringStats;

use std::num::NonZeroU64;

use crate::clipboard::ClipboardPolicy;
use crate::effects::{
    Answer, Effects, ReplyQueue, ReplyStats, RequestId, DEFAULT_MAX_READS, REPLY_QUEUE_CAP,
};
use crate::parser::{DecodeStats, Decoder, Parser, ParserStats, ValidatedLimits};
use crate::storage::{Size, SizeError};

/// What builds an [`Engine`]; the host-facing constructor takes the host's configuration instead.
#[derive(Clone, Copy, Debug)]
pub struct EngineConfig {
    /// Rows and columns.
    pub size: Size,
    /// Parser budgets.
    pub limits: ValidatedLimits,
    /// What programs may do with the clipboard (denied unless the host opts in).
    pub clipboard: ClipboardPolicy,
    /// Unresolved clipboard reads before the rest are answered empty.
    pub max_reads: u8,
    /// Accounted bytes the reply queue holds before it starts dropping.
    pub reply_cap: usize,
    /// Seed of the storage tables' hashing; never zero.
    pub seed: NonZeroU64,
}

impl EngineConfig {
    /// Defaults for `size`: default parser limits, clipboard denied, 8 reads, 256 KiB of replies.
    ///
    /// A host passes `HostConfig::product(..).seed`; tests pass a fixed one.
    pub fn new(size: Size, seed: NonZeroU64) -> EngineConfig {
        EngineConfig {
            size,
            limits: ValidatedLimits::DEFAULT,
            clipboard: ClipboardPolicy::DENY_ALL,
            max_reads: DEFAULT_MAX_READS,
            reply_cap: REPLY_QUEUE_CAP,
            seed,
        }
    }
}

/// One pane's terminal front end: bytes in, effects and replies out.
pub struct Engine {
    pub(super) parser: Parser,
    pub(super) decoder: Decoder,
    pub(super) limits: ValidatedLimits,
    pub(super) m: Machine,
}

impl Engine {
    /// A terminal as after RIS over validated host facts.
    #[allow(clippy::expect_used)]
    pub fn new(host: HostInfo, limits: ValidatedLimits) -> Engine {
        let m = Machine::new(&host, REPLY_QUEUE_CAP, DEFAULT_MAX_READS)
            .expect("HostInfo validated the grid size");
        Engine::from_machine(m, limits)
    }

    fn from_machine(m: Machine, limits: ValidatedLimits) -> Engine {
        Engine {
            parser: Parser::new(),
            decoder: Decoder::new(),
            limits,
            m,
        }
    }

    /// A terminal as after RIS, from the product defaults and `cfg`.
    ///
    /// # Errors
    ///
    /// [`SizeError::TooLarge`] when the grid exceeds the cell cap; nothing is allocated then.
    pub fn with_config(cfg: EngineConfig) -> Result<Engine, SizeError> {
        let size = Size::checked(cfg.size.rows, cfg.size.cols)?;
        let mut host = HostConfig::product_seeded(size, cfg.seed);
        host.live.clipboard = cfg.clipboard;
        let m = Machine::new(&HostInfo(host), cfg.reply_cap, cfg.max_reads)?;
        Ok(Engine::from_machine(m, cfg.limits))
    }

    /// The seed the tables were built with; for tests and diagnostics, never derivable from output.
    pub fn hash_seed(&self) -> NonZeroU64 {
        self.m.seed
    }

    /// Figures of the style, cluster and link tables.
    pub fn table_usage(&self) -> crate::storage::TableUsage {
        self.m.screens.tables().usage()
    }

    /// The resolved prefix of the reply queue, as slices to write to the PTY.
    pub fn replies(&self) -> impl Iterator<Item = &[u8]> + '_ {
        self.m.queue.readable()
    }

    /// The host wrote `n` bytes of [`replies`](Self::replies); it never drops or reorders them.
    pub fn consume_replies(&mut self, n: usize) {
        self.m.queue.consume(n);
    }

    /// The reply queue, read-only (counters, byte accounting).
    pub fn reply_queue(&self) -> &ReplyQueue {
        &self.m.queue
    }

    /// Unresolved request ids, in issue order.
    pub fn outstanding(&self) -> impl Iterator<Item = RequestId> + '_ {
        self.m.table.outstanding()
    }

    /// Mode 2026: while set the renderer keeps its last frame.
    pub fn sync_output(&self) -> bool {
        self.m.sync_output()
    }

    /// The grid size.
    pub fn size(&self) -> Size {
        self.m.term.size
    }

    /// The parser's counters.
    pub fn parser_stats(&self) -> &ParserStats {
        self.parser.stats()
    }

    /// The decoder's counters.
    pub fn decode_stats(&self) -> &DecodeStats {
        self.decoder.stats()
    }

    /// The reply queue's counters.
    pub fn reply_stats(&self) -> &ReplyStats {
        self.m.queue.stats()
    }

    /// The wiring counters.
    pub fn wiring_stats(&self) -> WiringStats {
        self.m.stats
    }

    /// Resolves request `id`. `false` for an unknown or already resolved id, and for an answer of
    /// the wrong kind (which cancels the request).
    pub fn answer(&mut self, id: RequestId, answer: Answer, fx: &mut Effects) -> bool {
        self.m.answer(id, answer, fx)
    }

    /// Resolves `id` with the empty answer (or the typed error) and tells the host to close its dialog.
    pub fn cancel(&mut self, id: RequestId, fx: &mut Effects) -> bool {
        self.m.cancel(id, fx)
    }

    /// Cancels every outstanding request in id order; call it before dropping the engine.
    pub fn cancel_all(&mut self, fx: &mut Effects) {
        self.m.cancel_all(fx);
    }
}
