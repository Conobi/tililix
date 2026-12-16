//! Row counts of sealed blocks at a width, resumable and remembered in each block's memo.

use crate::storage::block::{Block, LineFlags, WidthState};
use crate::storage::codec::BlockCodec;
use crate::storage::line_api::BlockCache;
use crate::storage::wrap::{PlaceState, WrapCursor, Wrapped};
use crate::sync::{lock, Arc};
use crate::unicode::WidthMode;

/// The width mode a line was stored with.
pub(crate) fn mode_of(flags: LineFlags) -> WidthMode {
    if flags.has(LineFlags::LEGACY_WIDTH) {
        WidthMode::Legacy
    } else {
        WidthMode::Grapheme
    }
}

/// Cumulative rows per block at one width, built once every block is exact.
#[derive(Debug)]
pub struct RowIndex {
    pub(crate) width: u16,
    /// `ends[i]`: rows from the first block's first line up to the end of block `i`.
    pub(crate) ends: Vec<u64>,
    /// Rows of the lines of the first block that lie below `first_line` (hidden).
    pub(crate) base: u64,
}

/// What one `scan_block` call did.
pub(crate) struct BlockScan {
    pub(crate) state: WidthState,
    pub(crate) scanned: usize,
}

/// The state remembered for `block` at `width`.
pub(crate) fn state_of(block: &Block, width: u16) -> Option<WidthState> {
    lock(block.memo()).get(width)
}

/// Whether `new` is further along than `old`.
fn further(new: WidthState, old: Option<WidthState>) -> bool {
    match (new, old) {
        (_, None) => true,
        (WidthState::Exact { .. }, Some(WidthState::Partial { .. })) => true,
        (WidthState::Exact { .. }, Some(WidthState::Exact { .. })) => false,
        (WidthState::Partial { .. }, Some(WidthState::Exact { .. })) => false,
        (
            WidthState::Partial {
                next_line: a,
                byte_in_line: x,
                ..
            },
            Some(WidthState::Partial {
                next_line: b,
                byte_in_line: y,
                ..
            }),
        ) => (a, x) > (b, y),
    }
}

/// Continues the scan of `block` at `width` from what its memo remembers, spends about `budget`
/// bytes of text (a line that fits one row costs 1 and is not decoded), and stores the further
/// progress. A block that fails to decode counts one row per line.
pub(crate) fn scan_block(
    block: &Arc<Block>,
    codec: &dyn BlockCodec,
    cache: &mut BlockCache,
    width: u16,
    mut budget: usize,
) -> BlockScan {
    let stored = state_of(block, width);
    if let Some(s @ WidthState::Exact { .. }) = stored {
        return BlockScan {
            state: s,
            scanned: 0,
        };
    }
    let (mut line, mut byte, mut col, mut rows) = match stored {
        Some(WidthState::Partial {
            next_line,
            byte_in_line,
            col_in_row,
            rows_so_far,
        }) => (
            usize::try_from(next_line).unwrap_or(usize::MAX),
            usize::try_from(byte_in_line).unwrap_or(usize::MAX),
            col_in_row,
            rows_so_far,
        ),
        _ => (0, 0, 0, 0),
    };
    let n = block.line_count();
    let n32 = u32::try_from(n).unwrap_or(u32::MAX);
    let mut scanned = 0_usize;
    let mut decoded = None;
    let mut bad = false;
    while line < n {
        if budget == 0 {
            break;
        }
        let cells = block.cells(line).unwrap_or(0);
        if byte == 0 && col == 0 && cells <= u32::from(width.max(1)) {
            rows = rows.saturating_add(1);
            line = line.saturating_add(1);
            scanned = scanned.saturating_add(1);
            budget = budget.saturating_sub(1);
            continue;
        }
        if decoded.is_none() {
            match cache.get(block, codec) {
                Ok(d) => decoded = Some(d),
                Err(_) => {
                    bad = true;
                    break;
                }
            }
        }
        let Some(lv) = decoded.as_ref().and_then(|d| d.line(line)) else {
            bad = true;
            break;
        };
        let cursor = WrapCursor {
            byte: u32::try_from(byte).unwrap_or(u32::MAX),
            cell: 0,
            state: PlaceState { row: 0, col },
        };
        let mut w = Wrapped::resume(lv.text, mode_of(lv.flags), width, cursor);
        let mut stopped = false;
        loop {
            if budget == 0 {
                stopped = true;
                break;
            }
            let Some(seg) = w.next() else { break };
            let l = seg.text.len().max(1);
            scanned = scanned.saturating_add(l);
            budget = budget.saturating_sub(l);
        }
        let c = w.cursor();
        if stopped && usize::try_from(c.byte).unwrap_or(usize::MAX) < lv.text.len() {
            rows = rows.saturating_add(c.state.row);
            col = c.state.col;
            byte = usize::try_from(c.byte).unwrap_or(usize::MAX);
            break;
        }
        rows = rows.saturating_add(c.state.row).saturating_add(1);
        line = line.saturating_add(1);
        byte = 0;
        col = 0;
    }
    let state = if bad {
        WidthState::Exact { rows: n32 }
    } else if line >= n {
        WidthState::Exact { rows }
    } else {
        WidthState::Partial {
            next_line: u32::try_from(line).unwrap_or(u32::MAX),
            byte_in_line: u32::try_from(byte).unwrap_or(u32::MAX),
            col_in_row: col,
            rows_so_far: rows,
        }
    };
    {
        let mut memo = lock(block.memo());
        if further(state, memo.get(width)) {
            memo.put(width, state);
        }
    }
    BlockScan { state, scanned }
}
