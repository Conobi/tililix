//! What a maintainer turn does to the copy, as a pure function of the
//! copy's coverage, the terminal's line range and at most one edit. No
//! clock, no I/O: the caller reads the lines each step names.

use std::ops::Range;

use super::schedule::{GAP_LIMIT, SLICE_CELLS};
use super::store::{Codec, Coverage, LineId, Rejected, Store};

/// A rewrite of lines already read: the lines `first_line..first_line + lines`. `first_line == 0
/// && lines == 0` marks lost edits (the source could not say which lines changed).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LineEdit {
    /// Sequence number, from 1 and rising.
    pub seq: u64,
    /// Id of the first line rewritten.
    pub first_line: u64,
    /// Lines rewritten from `first_line`.
    pub lines: u64,
}

impl LineEdit {
    /// An all-zero edit, to size a buffer a source fills.
    pub const EMPTY: Self = Self {
        seq: 0,
        first_line: 0,
        lines: 0,
    };
}

/// Bounds the plan is made with.
#[derive(Debug, Clone, Copy)]
pub struct Limits {
    /// More unread lines than this and the copy opens a gap.
    pub gap_lines: u64,
    /// Lines at the end read first after a gap opens.
    pub recent: u64,
}

impl Limits {
    /// The limits for a terminal `cols` wide: [`GAP_LIMIT`] slices of cells
    /// before a gap, one slice of recent lines.
    pub fn for_cols(cols: u16) -> Self {
        let cols = u64::from(cols.max(1));
        Limits {
            gap_lines: GAP_LIMIT * SLICE_CELLS / cols,
            recent: SLICE_CELLS / cols,
        }
    }
}

/// Why the copy is dropped and rebuilt.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClearWhy {
    /// A clear (ED 3, RIS) or a lost notice: the copy may hold erased history.
    Erased,
    /// The edit log overflowed.
    EditOverflow,
    /// More edits queued than the log keeps.
    TooManyEdits,
    /// A chunk failed to read twice.
    ChunkFailed,
    /// An edit rewrote more text than one splice may buffer.
    EditTooBig,
}

/// One maintenance step, in the order a turn runs them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step {
    /// Lines below this are gone.
    DropOld(LineId),
    /// Re-read these rewritten lines, all inside one part, and splice them
    /// in. No id moves.
    Edit(Range<LineId>),
    /// The end moved back: remove the lines from this one on.
    CutEnd(LineId),
    /// Read and add these new complete lines.
    Append(Range<LineId>),
    /// A flood: leave `gap` unread for now and start the newest part at
    /// `newest_from` (read newest first).
    OpenGap {
        gap: Range<LineId>,
        newest_from: LineId,
    },
}

/// The steps of one turn over the terminal's lines `first..end`: drop the
/// pruned, apply `edit`, cut the end, append, open a gap if too much is
/// unread. Never clears: the caller does that before asking for a plan.
pub fn plan(
    copy: &Coverage,
    first: LineId,
    end: LineId,
    edit: Option<LineEdit>,
    limits: &Limits,
) -> Vec<Step> {
    let mut steps = Vec::new();
    let mut older = copy.older.clone();
    let mut newest = copy.newest.clone();
    let empty = older.is_empty() && newest.is_empty() && older.end >= newest.start;

    // Drop the pruned.
    let start = if older.end < newest.start || !older.is_empty() {
        older.start
    } else {
        newest.start
    };
    if !empty && first > start {
        steps.push(Step::DropOld(first));
        older.start = older.start.max(first).min(older.end);
        newest.start = newest.start.max(first).min(newest.end);
    }
    let gap = |o: &Range<LineId>, n: &Range<LineId>| o.end < n.start;

    // The edit. A rewrite moves no id, so it is a splice inside one part; one
    // that reaches the end or spans the gap cuts the copy back to its first
    // line instead. Lines of it that no part holds (below the copy, in the
    // gap) are read fresh when the fill or the append gets to them.
    if let Some(e) = edit.filter(|_| !empty) {
        let front = if gap(&older, &newest) || !older.is_empty() {
            older.start
        } else {
            newest.start
        };
        let (from, to) = (e.first_line.max(first).max(front), e.first_line + e.lines);
        let hit = |p: &Range<LineId>| from.max(p.start)..to.min(p.end);
        let (in_older, in_newest) = (hit(&older), hit(&newest));
        if from >= to || from >= newest.end {
            // Nothing the copy holds is in it.
        } else if to > newest.end || (!in_older.is_empty() && !in_newest.is_empty()) {
            steps.push(Step::CutEnd(from));
            if gap(&older, &newest) && from <= newest.start {
                newest = older.clone();
                older = newest.start..newest.start;
            }
            newest.end = from.max(newest.start).min(newest.end);
        } else if !in_older.is_empty() {
            steps.push(Step::Edit(in_older));
        } else if !in_newest.is_empty() {
            steps.push(Step::Edit(in_newest));
        }
    }

    // Cut the end.
    if !empty && end < newest.end {
        steps.push(Step::CutEnd(end));
        newest.end = end.max(newest.start);
    }

    // Append, or flood.
    let cur_end = if empty || newest.end < first {
        first
    } else {
        newest.end
    };
    if end > cur_end {
        let unread = end - cur_end;
        if unread > limits.gap_lines {
            let newest_from = (end - limits.recent.min(unread)).max(cur_end);
            let gap_start = if !empty && gap(&older, &newest) {
                older.end.max(first)
            } else {
                cur_end
            };
            steps.push(Step::OpenGap {
                gap: gap_start..newest_from,
                newest_from,
            });
            steps.push(Step::Append(newest_from..end));
        } else {
            steps.push(Step::Append(cur_end..end));
        }
    }
    steps
}

/// Applies `step` to `store`. `text` is what the step read: the new text of
/// an `Edit`, the lines of an `Append` (an unfinished last line included,
/// see [`Store::append_piece`]); empty for the others.
pub fn apply_step(
    store: &mut Store,
    step: &Step,
    text: &[u8],
    codec: &mut dyn Codec,
) -> Result<(), Rejected> {
    match step {
        Step::DropOld(first) => store.drop_below(*first),
        Step::CutEnd(end) => store.cut_end(*end, codec),
        Step::Edit(lines) => return store.splice(lines.clone(), text, codec),
        Step::Append(lines) => return store.append_piece(lines.start, text, codec),
        Step::OpenGap { gap, newest_from } => {
            if store.coverage().newest.is_empty() && store.gap().is_none() {
                // Anchor the empty copy at the gap's start.
                let _ = store.append_lines(gap.start, b"", codec);
            }
            store.open_gap(*newest_from);
        }
    }
    Ok(())
}

#[cfg(test)]
#[path = "sync_tests.rs"]
mod tests;
