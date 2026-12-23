//! Row counts of sealed blocks at a width, resumable and remembered in each block's memo.

use crate::storage::block::{Block, LineFlags, WidthState};
use crate::storage::codec::BlockCodec;
use crate::storage::line_api::BlockCache;
use crate::storage::wrap::{rows_for, rows_of_text, PlaceState, WrapCursor, Wrapped};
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

/// Rows at `width` of a line of `cells` cells when they alone tell: it fits one row, or it holds only
/// one-cell clusters, which fill every row to the edge. `None`: its text must be walked.
pub(crate) fn rows_by_cells(cells: u32, flags: LineFlags, width: u16) -> Option<u32> {
    (cells <= u32::from(width.max(1)) || flags.has(LineFlags::SIMPLE_WIDTH))
        .then(|| rows_for(cells, width))
}

/// Rows of a stored line at `width`.
pub(crate) fn rows_of_line(text: &str, cells: u32, flags: LineFlags, width: u16) -> u32 {
    rows_by_cells(cells, flags, width).unwrap_or_else(|| rows_of_text(text, mode_of(flags), width))
}

/// What one `scan_block` call did.
pub(crate) struct BlockScan {
    pub(crate) state: WidthState,
    pub(crate) scanned: usize,
}

/// The state remembered for `block` at `width`.
///
/// A block whose every line is told by its cell count is exact at once, from its resident table,
/// and remembered like a scanned one.
pub(crate) fn state_of(block: &Block, width: u16) -> Option<WidthState> {
    super::row_map::note_state_of();
    let mut memo = lock(block.memo());
    if let Some(s) = memo.get(width) {
        return Some(s);
    }
    let rows = block.rows_from_cells(width)?;
    let state = WidthState::Exact { rows };
    memo.put(width, state);
    Some(state)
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
/// bytes of text (a line whose cell count tells its rows costs 1 and is not decoded), and stores the further
/// progress. A block that fails to decode counts one row per line; one whose lines are all told by their
/// cells is never decoded, so its damage shows only when it is read.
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
        let flags = block.flags(line).unwrap_or(LineFlags::empty());
        let known = rows_by_cells(cells, flags, width).filter(|_| byte == 0 && col == 0);
        if let Some(known) = known {
            rows = rows.saturating_add(known);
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
