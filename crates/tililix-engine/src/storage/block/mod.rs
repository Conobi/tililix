//! The frozen block format: constants, line flags, the writer, the validating decoder.

pub(crate) mod decode;
pub mod format;
mod memo;
pub mod varint;
mod writer;

pub use format::{
    LineFlags, BLOCK_OVERHEAD_BYTES, FORMAT_VERSION, INLINE_COMPRESS_BYTES, MAX_BLOCK_LINES,
    MAX_BLOCK_PAYLOAD_BYTES, MAX_LINE_BYTES, PIECE_PAYLOAD_BYTES, PIECE_SLACK_BYTES,
    RESIDENT_BYTES_PER_LINE, SEAL_PAYLOAD_BYTES,
};

pub use decode::{decode_payload, resolve_run_bytes, DecodedBlock, LineView, Run, StyledRun};
pub use format::{LinkOwned, PaletteEntry};
pub use memo::{WidthEntry, WidthMemo, WidthState};
pub(crate) use writer::PALETTE_CAP;
pub use writer::{BlockWriter, WriterLine};

use crate::storage::codec::{BlockCodec, CodecError};
use crate::sync::{Arc, Mutex};

/// What a block holds; `Region` arrives with region blocks.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[non_exhaustive]
pub enum BlockKind {
    /// Ordinary scrollback lines.
    Ordinary,
}

/// An immutable sealed block: a resident table (cells and flags per line) and the payload,
/// raw or packed. Every decode re-validates the payload against the resident table.
#[derive(Debug)]
pub struct Block {
    kind: BlockKind,
    cells: Box<[u32]>,
    flags: Box<[LineFlags]>,
    /// Lines without `SIMPLE_WIDTH`, counted once at construction: zero means the cells alone give the
    /// block's rows at any width, so no text is read and no scan is needed.
    walk_lines: u32,
    text_bytes: u64,
    raw_len: usize,
    data: Box<[u8]>,
    packed: bool,
    memo: Arc<Mutex<WidthMemo>>,
}

/// Lines of `flags` that are not `SIMPLE_WIDTH`.
fn count_walk_lines(flags: &[LineFlags]) -> u32 {
    let n = flags
        .iter()
        .filter(|f| !f.has(LineFlags::SIMPLE_WIDTH))
        .count();
    u32::try_from(n).unwrap_or(u32::MAX)
}

impl Block {
    /// Seals a writer's closed lines into a raw block.
    pub fn from_writer(writer: BlockWriter) -> Block {
        let (payload, cells, flags, text_bytes) = writer.into_parts();
        Block::from_raw_parts(payload, cells, flags, text_bytes)
    }

    /// Wraps an arbitrary payload and resident table without validating either; decoding
    /// validates. The entry point for tests and fuzzers.
    pub fn from_raw_parts(
        payload: Vec<u8>,
        cells: Vec<u32>,
        flags: Vec<LineFlags>,
        text_bytes: u64,
    ) -> Block {
        let walk_lines = count_walk_lines(&flags);
        Block {
            kind: BlockKind::Ordinary,
            raw_len: payload.len(),
            walk_lines,
            cells: cells.into_boxed_slice(),
            flags: flags.into_boxed_slice(),
            text_bytes,
            data: payload.into_boxed_slice(),
            packed: false,
            memo: Arc::new(Mutex::new(WidthMemo::default())),
        }
    }

    /// The block kind.
    pub fn kind(&self) -> BlockKind {
        self.kind
    }
    /// Lines in the block.
    pub fn line_count(&self) -> usize {
        self.cells.len()
    }
    /// Cells of line `i` (unwrapped).
    pub fn cells(&self, i: usize) -> Option<u32> {
        self.cells.get(i).copied()
    }
    /// Flags of line `i`.
    pub fn flags(&self, i: usize) -> Option<LineFlags> {
        self.flags.get(i).copied()
    }
    /// Rows the block takes at `width` when its cell counts alone tell, i.e. every line is `SIMPLE_WIDTH`
    /// (no wide cell, nothing that joins): `None` when some line's text has to be walked. Reads the
    /// resident table only, never the payload.
    pub fn rows_from_cells(&self, width: u16) -> Option<u32> {
        (self.walk_lines == 0).then(|| {
            let w = u32::from(width.max(1));
            self.cells.iter().fold(0_u32, |rows, &c| {
                rows.saturating_add(if c <= w { 1 } else { c.div_ceil(w) })
            })
        })
    }
    /// Total text bytes the payload must hold.
    pub fn text_bytes(&self) -> u64 {
        self.text_bytes
    }
    /// Bytes held for the payload (packed or raw).
    pub fn stored_len(&self) -> usize {
        self.data.len()
    }
    /// Payload size once unpacked.
    pub fn raw_len(&self) -> usize {
        self.raw_len
    }
    /// Whether the payload is compressed.
    pub fn is_packed(&self) -> bool {
        self.packed
    }
    /// Bytes charged to the budget: overhead, six per line, and the stored payload.
    pub fn resident_bytes(&self) -> u64 {
        let lines = u64::try_from(self.cells.len()).unwrap_or(u64::MAX);
        BLOCK_OVERHEAD_BYTES
            .saturating_add(lines.saturating_mul(RESIDENT_BYTES_PER_LINE))
            .saturating_add(u64::try_from(self.data.len()).unwrap_or(u64::MAX))
    }
    /// The shared width memo.
    pub fn memo(&self) -> &Arc<Mutex<WidthMemo>> {
        &self.memo
    }

    /// The packed twin of a raw block, or `None` when already packed or packing saves nothing.
    pub fn compressed(&self, codec: &dyn BlockCodec) -> Option<Block> {
        if self.packed {
            return None;
        }
        let mut out = Vec::new();
        codec.compress(&self.data, &mut out);
        // An empty result means the codec could not pack: keep the raw block.
        (!out.is_empty() && out.len() < self.data.len()).then(|| Block {
            kind: self.kind,
            cells: self.cells.clone(),
            flags: self.flags.clone(),
            walk_lines: self.walk_lines,
            text_bytes: self.text_bytes,
            raw_len: self.raw_len,
            data: out.into_boxed_slice(),
            packed: true,
            memo: Arc::clone(&self.memo),
        })
    }

    /// Unpacks if needed, validates and decodes every line.
    pub fn decode(&self, codec: &dyn BlockCodec) -> Result<DecodedBlock, CodecError> {
        if self.packed {
            let mut raw = Vec::new();
            codec.decompress(&self.data, self.raw_len, &mut raw)?;
            decode_payload(&raw, &self.cells, &self.flags, self.text_bytes)
        } else {
            decode_payload(&self.data, &self.cells, &self.flags, self.text_bytes)
        }
    }

    /// A copy whose decode always fails; for tests of the corrupt-block policy. The resident
    /// size is unchanged, so the store's byte total stays right.
    pub(crate) fn corrupted_copy(&self) -> Block {
        Block {
            kind: self.kind,
            cells: self.cells.clone(),
            flags: self.flags.clone(),
            walk_lines: self.walk_lines,
            text_bytes: self.text_bytes.saturating_add(1),
            raw_len: self.raw_len,
            data: self.data.clone(),
            packed: self.packed,
            memo: Arc::clone(&self.memo),
        }
    }

    /// Stored bytes and cell table, for tests that corrupt them.
    #[doc(hidden)]
    pub fn debug_payload(&self) -> (&[u8], &[u32]) {
        (&self.data, &self.cells)
    }
}
