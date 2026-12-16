//! The `Engine` skeleton: the parser, the decoder and the apply state behind one owner. The behaviour
//! layer extends it (host facts, storage, frame capture) without changing the feed loop.

mod machine;
mod stub;

pub(crate) use machine::Machine;
pub use machine::WiringStats;
pub(super) use stub::Stub;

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
    /// Seed of the storage tables' hashing.
    pub seed: u64,
}

impl EngineConfig {
    /// Defaults for `size`: default parser limits, clipboard denied, 8 reads, 256 KiB of replies.
    pub fn new(size: Size) -> EngineConfig {
        EngineConfig {
            size,
            limits: ValidatedLimits::DEFAULT,
            clipboard: ClipboardPolicy::DENY_ALL,
            max_reads: DEFAULT_MAX_READS,
            reply_cap: REPLY_QUEUE_CAP,
            seed: 0,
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
    /// A terminal as after RIS.
    ///
    /// # Errors
    ///
    /// [`SizeError::TooLarge`] when the grid exceeds the cell cap; nothing is allocated then.
    pub fn with_config(cfg: EngineConfig) -> Result<Engine, SizeError> {
        Ok(Engine {
            parser: Parser::new(),
            decoder: Decoder::new(),
            limits: cfg.limits,
            m: Machine::new(&cfg)?,
        })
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
        self.m.answer(&mut Stub, id, answer, fx)
    }

    /// Resolves `id` with the empty answer (or the typed error) and tells the host to close its dialog.
    pub fn cancel(&mut self, id: RequestId, fx: &mut Effects) -> bool {
        self.m.cancel(&mut Stub, id, fx)
    }

    /// Cancels every outstanding request in id order; call it before dropping the engine.
    pub fn cancel_all(&mut self, fx: &mut Effects) {
        self.m.cancel_all(&mut Stub, fx);
    }

    /// The screens, for harness tests that seed or read history; the wiring does not print yet.
    #[cfg(any(test, feature = "harness"))]
    #[doc(hidden)]
    pub fn screens_mut(&mut self) -> &mut crate::storage::ScreenSet {
        &mut self.m.screens
    }

    /// RIS from the host.
    pub fn reset(&mut self, fx: &mut Effects) {
        self.m.ris(&mut Stub, fx);
    }

    /// The host's 1 s call after a synchronized-output hold: resets mode 2026.
    pub fn sync_timeout(&mut self, fx: &mut Effects) {
        self.m.sync_timeout(fx);
    }
}
