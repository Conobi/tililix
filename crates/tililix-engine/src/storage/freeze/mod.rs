//! The synchronous freeze path: pending rows become stored lines in an open tail, which seals
//! into immutable blocks.

#[cfg(test)]
mod accounting_tests;
#[cfg(test)]
mod palette_tests;
mod raw;
mod retreat;
mod row;
mod runs;
mod store;
mod tail;

pub use raw::RawStep;
pub use retreat::{Pruned, Retreated, RevLines};
pub(crate) use row::{emit_cell, keep_end};
pub(crate) use store::id_of;
pub use store::{Frozen, FrozenLine};

use crate::storage::block::{
    INLINE_COMPRESS_BYTES, MAX_BLOCK_LINES, MAX_LINE_BYTES, SEAL_PAYLOAD_BYTES,
};

/// Smallest `max_line_bytes`: two maximal clusters, so a cut always makes progress.
pub const MIN_LINE_BYTES: usize = 520;

/// Freeze knobs. The defaults are the product values; tests shrink them.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct FreezeLimits {
    /// Longest stored line text before the line is cut into pieces.
    pub max_line_bytes: usize,
    /// Pending rows that make a freeze due.
    pub batch_rows: usize,
    /// Closed lines at which the tail seals.
    pub seal_lines: usize,
    /// Closed payload bytes at which the tail seals.
    pub seal_payload: usize,
    /// Compress sealed blocks up to `INLINE_COMPRESS_BYTES` at seal.
    pub compress_at_seal: bool,
    /// Raw sealed bytes after which seals compress inline.
    pub max_raw_sealed_bytes: usize,
    /// Staged plain-line bytes before the oldest are encoded; 0 turns staging off.
    pub max_staged_bytes: usize,
    /// Let the freezer take the SIMPLE fast paths.
    pub use_simple_flag: bool,
    /// Encode rows run by run; off, every row takes the per-cell reference path (the oracle of the encoder tests).
    pub use_row_encoder: bool,
}

/// Largest staged or raw byte limit `clamped` allows.
const MAX_BATCH_BYTES: usize = 64 << 20;

impl Default for FreezeLimits {
    fn default() -> FreezeLimits {
        FreezeLimits {
            max_line_bytes: MAX_LINE_BYTES,
            batch_rows: 64,
            seal_lines: MAX_BLOCK_LINES,
            seal_payload: SEAL_PAYLOAD_BYTES,
            compress_at_seal: false,
            max_raw_sealed_bytes: 4 << 20,
            max_staged_bytes: 8 << 20,
            use_simple_flag: true,
            use_row_encoder: true,
        }
    }
}

impl FreezeLimits {
    /// The limits with `max_line_bytes` clamped into `MIN_LINE_BYTES..=1 MiB`.
    #[must_use]
    pub fn with_max_line_bytes(self, bytes: usize) -> FreezeLimits {
        FreezeLimits {
            max_line_bytes: bytes.clamp(MIN_LINE_BYTES, MAX_LINE_BYTES),
            ..self
        }
    }

    /// The limits brought inside what the block format can decode: a block holds at most
    /// `MAX_BLOCK_LINES` lines, sealing above `SEAL_PAYLOAD_BYTES` could push a block past the
    /// payload cap (every line in it would then read as corrupt), and a line is
    /// `MIN_LINE_BYTES..=MAX_LINE_BYTES`. The store applies it, so limits read back are clamped.
    #[must_use]
    pub fn clamped(self) -> FreezeLimits {
        FreezeLimits {
            seal_lines: self.seal_lines.clamp(1, MAX_BLOCK_LINES),
            seal_payload: self.seal_payload.clamp(1, SEAL_PAYLOAD_BYTES),
            max_line_bytes: self.max_line_bytes.clamp(MIN_LINE_BYTES, MAX_LINE_BYTES),
            max_staged_bytes: self.max_staged_bytes.min(MAX_BATCH_BYTES),
            max_raw_sealed_bytes: self.max_raw_sealed_bytes.min(MAX_BATCH_BYTES),
            ..self
        }
    }

    /// Payload size up to which a sealed block is compressed at seal.
    pub const fn inline_compress_bytes(&self) -> usize {
        INLINE_COMPRESS_BYTES
    }
}

/// What one freeze call did.
#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub struct FreezeReport {
    /// Pending rows consumed.
    pub rows: usize,
    /// Stored lines closed (pieces count).
    pub lines_closed: u64,
    /// Blocks sealed.
    pub blocks_sealed: u64,
    /// Pieces cut by the size limits.
    pub pieces_cut: u64,
    /// Blocks compressed at seal.
    pub blocks_compressed: u64,
    /// Row spans appended by the SIMPLE fast path.
    pub simple_rows: u64,
    /// Staged lines encoded into the block writer.
    pub lines_encoded: usize,
    /// Cells written by the per-run loop of non-simple rows.
    pub run_cells: u64,
    /// Payload bytes of raw blocks tried by compression.
    pub compressed_bytes: u64,
}

impl FreezeReport {
    /// Adds `other`'s counts.
    pub fn merge(&mut self, other: &FreezeReport) {
        self.rows = self.rows.saturating_add(other.rows);
        self.lines_closed = self.lines_closed.saturating_add(other.lines_closed);
        self.blocks_sealed = self.blocks_sealed.saturating_add(other.blocks_sealed);
        self.pieces_cut = self.pieces_cut.saturating_add(other.pieces_cut);
        self.blocks_compressed = self
            .blocks_compressed
            .saturating_add(other.blocks_compressed);
        self.simple_rows = self.simple_rows.saturating_add(other.simple_rows);
        self.lines_encoded = self.lines_encoded.saturating_add(other.lines_encoded);
        self.run_cells = self.run_cells.saturating_add(other.run_cells);
        self.compressed_bytes = self.compressed_bytes.saturating_add(other.compressed_bytes);
    }
}
