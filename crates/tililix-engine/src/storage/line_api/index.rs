//! The row index: per-block row counts of the sealed history at one width, shared by every
//! published view, answering row questions at once from estimates that counts replace in place.
//!
//! Rows count from the first row of `first_line`. A block's value is exact once its width scan
//! finished, else a lower bound (`max(lines, ceil(cells / width))`, raised by a partial scan).
//! Locks: the index mutex is taken last and briefly, never across a scan, a decode or a
//! `BlockCache` call; a block memo lock is a leaf (nobody takes the index while holding one).

use std::collections::VecDeque;

use super::row_map::{
    scan_counted, BlockSpan, NaiveRows, RowGuess, Rows, SealedRows, REFINE_MAX_BYTES,
};
use super::rows::state_of;
use super::space::LineSpace;
use super::types::{WidthProgress, WidthStep};
use super::BlockCache;
use crate::storage::block::{WidthMemo, WidthState};
use crate::storage::codec::BlockCodec;
use crate::storage::freeze::id_of;
use crate::storage::history::{BlockList, Entry, HistoryView, ReadError};
use crate::storage::ids::{LineId, Pos};
use crate::sync::{lock, Arc, Mutex};

/// Prefix sums of per-block rows with point updates and a descent by row.
#[derive(Debug, Default)]
struct Fenwick {
    /// Node `k` (1-based) at `t[k - 1]`.
    t: Vec<u64>,
    /// The values the nodes sum.
    v: Vec<u64>,
}

impl Fenwick {
    /// Sum of the first `k` values.
    fn prefix(&self, mut k: usize) -> u64 {
        let mut sum = 0_u64;
        while k > 0 {
            sum = sum.wrapping_add(self.t.get(k.wrapping_sub(1)).copied().unwrap_or(0));
            k &= k.wrapping_sub(1);
        }
        sum
    }

    fn push(&mut self, x: u64) {
        let n = self.v.len().wrapping_add(1);
        let from = n.wrapping_sub(n & n.wrapping_neg());
        let node = x
            .wrapping_add(self.prefix(n.wrapping_sub(1)))
            .wrapping_sub(self.prefix(from));
        self.v.push(x);
        self.t.push(node);
    }

    fn set(&mut self, i: usize, x: u64) {
        let Some(old) = self.v.get_mut(i) else { return };
        let delta = x.wrapping_sub(*old);
        *old = x;
        let mut k = i.wrapping_add(1);
        while k <= self.t.len() {
            if let Some(n) = self.t.get_mut(k.wrapping_sub(1)) {
                *n = n.wrapping_add(delta);
            }
            k = k.wrapping_add(k & k.wrapping_neg());
        }
    }

    /// How many leading values sum to at most `target`.
    fn upper(&self, target: u64) -> usize {
        let n = self.t.len();
        let Some(top) = n.checked_ilog2() else {
            return 0;
        };
        let (mut at, mut left, mut bit) = (0_usize, target, 1_usize << top);
        while bit > 0 {
            let next = at.wrapping_add(bit);
            if let Some(&s) = self.t.get(next.wrapping_sub(1)).filter(|_| next <= n) {
                if s <= left {
                    at = next;
                    left = left.wrapping_sub(s);
                }
            }
            bit >>= 1;
        }
        at
    }

    fn truncate(&mut self, keep: usize) {
        self.v.truncate(keep);
        self.t.truncate(keep);
    }

    /// Drops the first `k` values and rebuilds the nodes in O(n).
    fn drop_front(&mut self, k: usize) {
        self.v.drain(..k.min(self.v.len())).for_each(drop);
        self.t.clear();
        self.t.extend_from_slice(&self.v);
        for i in 1..=self.t.len() {
            let j = i.wrapping_add(i & i.wrapping_neg());
            let add = self.t.get(i.wrapping_sub(1)).copied().unwrap_or(0);
            if let Some(n) = self
                .t
                .get_mut(j.wrapping_sub(1))
                .filter(|_| j <= self.v.len())
            {
                *n = n.wrapping_add(add);
            }
        }
    }

    fn rebuild(&mut self, values: Vec<u64>) {
        self.v = values;
        self.drop_front(0);
    }
}

/// One tracked block. The memo `Arc` is the block's identity: a compressed twin shares it.
#[derive(Debug)]
struct Slot {
    cells_sum: u64,
    lines: u32,
    memo: Arc<Mutex<WidthMemo>>,
    exact: bool,
}

impl Slot {
    fn new(e: &Entry) -> Slot {
        let n = e.block.line_count();
        let cells_sum = (0..n).fold(0_u64, |a, i| {
            a.saturating_add(u64::from(e.block.cells(i).unwrap_or(0)))
        });
        Slot {
            cells_sum,
            lines: u32::try_from(n).unwrap_or(u32::MAX),
            memo: Arc::clone(e.block.memo()),
            exact: false,
        }
    }

    /// The row count to hold for `state` at `width`, and whether it is final. Never below the
    /// lower bound; a corrupt block is final with one row per line, which can be below it.
    fn value(&self, width: u16, state: Option<WidthState>) -> (u64, bool) {
        // A cluster is at most two cells and one never splits across rows, so at width 1 every
        // wide cluster takes a row of its own: cells / 2 is the bound there, cells / width above.
        let per_row = if width <= 1 { 2 } else { u64::from(width) };
        let est = u64::from(self.lines).max(self.cells_sum.div_ceil(per_row));
        match state {
            Some(WidthState::Exact { rows }) => (u64::from(rows), true),
            Some(WidthState::Partial {
                next_line,
                rows_so_far,
                ..
            }) => (
                est.max(
                    u64::from(rows_so_far)
                        .saturating_add(u64::from(self.lines.saturating_sub(next_line))),
                ),
                false,
            ),
            None => (est, false),
        }
    }
}

/// Rows of the hidden lines of the first tracked block, for `hidden` lines.
#[derive(Clone, Copy, Debug)]
struct Base {
    hidden: u64,
    rows: u64,
}

/// What a query needs besides the slots: where the visible range starts.
#[derive(Clone, Copy, Default, Debug)]
pub(super) struct Eff {
    /// List position of the first tracked block.
    b0: usize,
    /// Lines of that block below `first_line`.
    hidden: u64,
    /// Lines of that block at or above it.
    shown0: u64,
    /// Exact rows of the hidden lines.
    base: u64,
}

/// Where a row fell: the block (tracked position), the visible rows before it, and exactness.
#[derive(Clone, Copy, Debug)]
pub(super) struct Hit {
    b: usize,
    before: u64,
    block_exact: bool,
    all_exact: bool,
}

/// The index of one width over the tracked blocks, oldest first.
#[derive(Debug, Default)]
pub(super) struct State {
    width: u16,
    /// Bumps on a width change, a truncation and a clear: a scan result from before is dropped.
    generation: u64,
    /// Newest view id synced; older views never change the state.
    synced_view: u64,
    /// Ordinal (`BlockList::front_ord` + position) of the first tracked block.
    head: u64,
    slots: VecDeque<Slot>,
    tree: Fenwick,
    exact_count: usize,
    /// First slot not exact: everything before it is.
    cursor: usize,
    base: Option<Base>,
}

impl State {
    fn truncate(&mut self, keep: usize) {
        if keep >= self.slots.len() {
            return;
        }
        let gone = self.slots.iter().skip(keep).filter(|s| s.exact).count();
        self.exact_count = self.exact_count.saturating_sub(gone);
        self.slots.truncate(keep);
        self.tree.truncate(keep);
        self.cursor = self.cursor.min(keep);
        self.generation = self.generation.wrapping_add(1);
        if keep == 0 {
            self.base = None;
        }
    }

    /// Whether slot `i` is the block at list position `b0 + i`.
    fn same(&self, list: &BlockList, b0: usize, i: usize) -> bool {
        match (self.slots.get(i), list.get(b0.saturating_add(i))) {
            (Some(s), Some(e)) => Arc::ptr_eq(&s.memo, e.block.memo()),
            _ => false,
        }
    }

    /// Brings the slots in step with `list` (cost: blocks that came or went) and `first_line`
    /// (wholly hidden blocks are not tracked). `false`: this view cannot be served from here,
    /// answer privately. A width other than the index's is served only when `owner`, which resets
    /// every slot to the new width (the first width ever asked is adopted by anyone).
    pub(super) fn sync(
        &mut self,
        list: &BlockList,
        view_id: u64,
        first_line: u64,
        width: u16,
        owner: bool,
    ) -> bool {
        if view_id < self.synced_view {
            return false;
        }
        let width = width.max(1);
        if self.width == 0 {
            self.width = width;
        }
        let b0 = list.find(first_line).unwrap_or(list.len());
        let head = list
            .front_ord()
            .saturating_add(u64::try_from(b0).unwrap_or(u64::MAX));
        match head.cmp(&self.head) {
            std::cmp::Ordering::Greater => {
                let k = usize::try_from(head.saturating_sub(self.head))
                    .unwrap_or(usize::MAX)
                    .min(self.slots.len());
                let gone = self.slots.drain(..k).filter(|s| s.exact).count();
                self.exact_count = self.exact_count.saturating_sub(gone);
                self.tree.drop_front(k);
                self.cursor = self.cursor.saturating_sub(k);
                self.base = None;
            }
            std::cmp::Ordering::Less => {
                self.truncate(0);
                self.base = None;
            }
            std::cmp::Ordering::Equal => {}
        }
        self.head = head;
        let live = list.len().saturating_sub(b0);
        let mut keep = self.slots.len().min(live);
        if keep > 0 && !self.same(list, b0, keep.wrapping_sub(1)) {
            // matching blocks form a prefix: find the first that differs
            let (mut lo, mut hi) = (0_usize, keep.wrapping_sub(1));
            while lo < hi {
                let mid = lo.wrapping_add(hi.wrapping_sub(lo) / 2);
                if self.same(list, b0, mid) {
                    lo = mid.wrapping_add(1);
                } else {
                    hi = mid;
                }
            }
            keep = lo;
        }
        self.truncate(keep);
        for i in self.slots.len()..live {
            let Some(e) = list.get(b0.saturating_add(i)) else {
                break;
            };
            let slot = Slot::new(e);
            let (v, exact) = slot.value(self.width, state_of(&e.block, self.width));
            self.exact_count = self.exact_count.saturating_add(usize::from(exact));
            self.tree.push(v);
            self.slots.push_back(Slot { exact, ..slot });
        }
        self.synced_view = view_id;
        if width != self.width {
            if !owner {
                return false;
            }
            self.restart(list, b0, width);
        }
        self.reseed(list, b0);
        true
    }

    /// A new width: every slot back to its estimate there, counts re-read from the memos.
    fn restart(&mut self, list: &BlockList, b0: usize, width: u16) {
        self.width = width;
        self.generation = self.generation.wrapping_add(1);
        self.base = None;
        self.exact_count = 0;
        let mut values = Vec::with_capacity(self.slots.len());
        for (i, s) in self.slots.iter_mut().enumerate() {
            let state = list
                .get(b0.saturating_add(i))
                .and_then(|e| state_of(&e.block, width));
            let (v, exact) = s.value(width, state);
            s.exact = exact;
            self.exact_count = self.exact_count.saturating_add(usize::from(exact));
            values.push(v);
        }
        self.tree.rebuild(values);
        self.cursor = 0;
    }

    /// Moves the cursor over the blocks that became exact elsewhere (a stale view's scan, a
    /// count recorded at seal time).
    fn reseed(&mut self, list: &BlockList, b0: usize) {
        while let Some(s) = self.slots.get(self.cursor) {
            if !s.exact {
                let state = list
                    .get(b0.saturating_add(self.cursor))
                    .and_then(|e| state_of(&e.block, self.width));
                match state {
                    Some(st @ WidthState::Exact { .. }) => {
                        let (v, _) = s.value(self.width, Some(st));
                        self.finish(self.cursor, v);
                    }
                    _ => return,
                }
            }
            self.cursor = self.cursor.saturating_add(1);
        }
    }

    fn finish(&mut self, i: usize, v: u64) {
        if let Some(s) = self.slots.get_mut(i).filter(|s| !s.exact) {
            s.exact = true;
            self.exact_count = self.exact_count.saturating_add(1);
            self.tree.set(i, v);
        }
    }

    /// Stores a scan result for the block of ordinal `ord`; dropped when it is for another
    /// generation or another block.
    fn apply(&mut self, generation: u64, ord: u64, memo: &Arc<Mutex<WidthMemo>>, st: WidthState) {
        let Some(i) = ord
            .checked_sub(self.head)
            .and_then(|d| usize::try_from(d).ok())
        else {
            return;
        };
        let width = self.width;
        let Some(s) = self.slots.get(i) else { return };
        if generation != self.generation || !Arc::ptr_eq(&s.memo, memo) || s.exact {
            return;
        }
        let (v, exact) = s.value(width, Some(st));
        if exact {
            self.finish(i, v);
            while self.slots.get(self.cursor).is_some_and(|s| s.exact) {
                self.cursor = self.cursor.saturating_add(1);
            }
        } else if v > self.tree.v.get(i).copied().unwrap_or(0) {
            self.tree.set(i, v);
        }
    }

    /// Block 0 of an inexact count never shows fewer rows than it has visible lines.
    fn lift0(&self, eff: &Eff) -> u64 {
        match self.slots.front() {
            Some(s) if !s.exact => (eff.base.saturating_add(eff.shown0))
                .saturating_sub(self.tree.v.first().copied().unwrap_or(0)),
            _ => 0,
        }
    }

    /// Visible rows of the first `k` tracked blocks.
    fn visible(&self, k: usize, eff: &Eff) -> u64 {
        if k == 0 {
            return 0;
        }
        self.tree
            .prefix(k)
            .saturating_add(self.lift0(eff))
            .saturating_sub(eff.base)
    }

    pub(super) fn total(&self, eff: &Eff) -> Rows {
        Rows {
            rows: self.visible(self.slots.len(), eff),
            exact: self.exact_count == self.slots.len(),
        }
    }

    /// Visible rows before tracked block `b`, and whether every earlier block is exact.
    pub(super) fn before(&self, b: usize, eff: &Eff) -> Rows {
        Rows {
            rows: self.visible(b, eff),
            exact: self.cursor >= b,
        }
    }

    /// The block holding visible row `row`, descending over the prefix sums.
    pub(super) fn find(&self, row: u64, eff: &Eff) -> Option<Hit> {
        if row >= self.visible(self.slots.len(), eff) {
            return None;
        }
        let b = if row < self.visible(1, eff) {
            0
        } else {
            self.tree
                .upper(row.saturating_add(eff.base).saturating_sub(self.lift0(eff)))
        };
        let block_exact = self.slots.get(b)?.exact;
        Some(Hit {
            b,
            before: self.visible(b, eff),
            block_exact,
            all_exact: self.cursor > b,
        })
    }
}

/// The shared row index of one screen's history; every published view holds a clone.
#[derive(Debug, Default)]
pub struct RowIndex {
    state: Mutex<State>,
}

impl RowIndex {
    pub(crate) fn new() -> RowIndex {
        RowIndex::default()
    }

    /// Scans the blocks from the first not exact on within `step`, reporting each result here.
    /// `owner` calls (the engine's maintenance) may change the width; others never do. A view
    /// older than the index, or a width not served, scans the memos only.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn advance(
        &self,
        list: &BlockList,
        view_id: u64,
        first_line: u64,
        codec: &dyn BlockCodec,
        cache: &mut BlockCache,
        width: u16,
        step: WidthStep,
        owner: bool,
    ) -> WidthProgress {
        let width = width.max(1);
        let (mut budget, mut scanned) = (step.max_scan_bytes, 0_usize);
        loop {
            let task = {
                let mut st = lock(&self.state);
                if !st.sync(list, view_id, first_line, width, owner) {
                    drop(st);
                    return super::source::advance_blocks(list, codec, cache, width, step);
                }
                let at = st.cursor;
                let ord = st
                    .head
                    .saturating_add(u64::try_from(at).unwrap_or(u64::MAX));
                let pos = usize::try_from(ord.saturating_sub(list.front_ord())).unwrap_or(0);
                match list.get(pos).filter(|_| at < st.slots.len() && budget > 0) {
                    Some(e) => Ok((st.generation, ord, Arc::clone(&e.block))),
                    None => Err(WidthProgress {
                        blocks_done: st.exact_count,
                        blocks_total: st.slots.len(),
                        scanned_bytes: scanned,
                    }),
                }
            };
            let (generation, ord, block) = match task {
                Ok(t) => t,
                Err(done) => return done,
            };
            let s = scan_counted(&block, codec, cache, width, budget);
            budget = budget.saturating_sub(s.scanned);
            scanned = scanned.saturating_add(s.scanned);
            lock(&self.state).apply(generation, ord, block.memo(), s.state);
            if s.scanned == 0 && !matches!(s.state, WidthState::Exact { .. }) {
                budget = 0;
            }
        }
    }

    /// Test seam: the sealed row count of `snap` at `width` from an index built from scratch
    /// (never shared), to compare with the long-lived one.
    #[doc(hidden)]
    pub fn rebuilt_for_test(
        snap: &crate::storage::history::HistorySnapshot,
        width: u16,
        cache: &mut BlockCache,
    ) -> Result<Rows, ReadError> {
        snap.run(|s| IndexedRows::new(s).private(width, Some(cache), State::total_of))
    }
}

impl State {
    fn total_of(&self, eff: &Eff) -> Rows {
        self.total(eff)
    }
}

/// `SealedRows` over a `LineSpace`, answered by the shared index (or a private one when the
/// view or width is not the index's).
pub(crate) struct IndexedRows<'a, 's> {
    space: &'a LineSpace<'s>,
    naive: NaiveRows<'a, 's>,
}

impl<'a, 's> IndexedRows<'a, 's> {
    pub(crate) fn new(space: &'a LineSpace<'s>) -> IndexedRows<'a, 's> {
        IndexedRows {
            space,
            naive: NaiveRows::new(space),
        }
    }

    /// Where the tracked blocks start and how many of the first one's lines are visible.
    fn zone(&self) -> (usize, u64, u64) {
        let sp = self.space;
        let Some(b0) = sp.list.find(sp.first) else {
            return (sp.list.len(), 0, 0);
        };
        let e = sp.list.get(b0).map_or((0, 0), |e| (e.start, e.end()));
        (
            b0,
            sp.first.saturating_sub(e.0),
            e.1.saturating_sub(sp.first),
        )
    }

    /// Rows of the hidden lines `known.hidden..hidden` added to `known.rows`.
    fn hidden_rows(
        &self,
        b0: usize,
        hidden: u64,
        known: Option<Base>,
        width: u16,
        cache: &mut BlockCache,
    ) -> Result<u64, ReadError> {
        let Some(e) = self.space.list.get(b0) else {
            return Ok(0);
        };
        let from = known
            .filter(|k| k.hidden <= hidden)
            .unwrap_or(Base { hidden: 0, rows: 0 });
        let (mut rows, mut dec) = (from.rows, None);
        for i in from.hidden..hidden {
            let i = usize::try_from(i).unwrap_or(usize::MAX);
            let r = self.naive.line_in_block(e, i, width, &mut dec, cache)?;
            rows = rows.saturating_add(u64::from(r));
        }
        Ok(rows)
    }

    /// `f` over a state in step with the space's view: the shared index when it serves this
    /// view and width, else a private one built now.
    /// Without a `cache` the hidden-lines base is left out, for callers that never read it.
    fn read<R>(
        &self,
        width: u16,
        mut cache: Option<&mut BlockCache>,
        f: impl FnOnce(&State, &Eff) -> R,
    ) -> Result<R, ReadError> {
        let (sp, width) = (self.space, width.max(1));
        let (b0, hidden, shown0) = self.zone();
        let mut eff = Eff {
            b0,
            hidden,
            shown0,
            base: 0,
        };
        let known = {
            let mut st = lock(&sp.index.state);
            if st.sync(sp.list, sp.view_id, sp.first, width, false) {
                match st.base.filter(|b| b.hidden == hidden) {
                    Some(b) => {
                        eff.base = b.rows;
                        return Ok(f(&st, &eff));
                    }
                    None if hidden == 0 || cache.is_none() => {
                        return Ok(f(&st, &eff));
                    }
                    None => Some((st.generation, st.head, st.base)),
                }
            } else {
                None
            }
        };
        if let (Some((generation, head, base)), Some(c)) = (known, cache.as_deref_mut()) {
            let rows = self.hidden_rows(b0, hidden, base, width, c)?;
            let mut st = lock(&sp.index.state);
            if st.sync(sp.list, sp.view_id, sp.first, width, false)
                && st.generation == generation
                && st.head == head
            {
                st.base = Some(Base { hidden, rows });
                eff.base = rows;
                return Ok(f(&st, &eff));
            }
        }
        self.private(width, cache, f)
    }

    /// `f` over a state built here for this view and width, shared with nobody.
    fn private<R>(
        &self,
        width: u16,
        cache: Option<&mut BlockCache>,
        f: impl FnOnce(&State, &Eff) -> R,
    ) -> Result<R, ReadError> {
        let (sp, width) = (self.space, width.max(1));
        let (b0, hidden, shown0) = self.zone();
        let mut st = State::default();
        st.sync(sp.list, sp.view_id, sp.first, width, true);
        let base = match cache {
            Some(c) if hidden > 0 => self.hidden_rows(b0, hidden, None, width, c)?,
            _ => 0,
        };
        Ok(f(
            &st,
            &Eff {
                b0,
                hidden,
                shown0,
                base,
            },
        ))
    }

    fn not_sealed(&self) -> ReadError {
        let end = id_of(self.space.sealed_end);
        ReadError::NotSealed {
            first_line: end,
            end_line: end,
        }
    }

    /// The sealed line `id` as `(list position, entry)`.
    fn block_of(&self, id: LineId) -> Result<(usize, &'a Entry), ReadError> {
        let sp = self.space;
        let raw = id.get();
        if raw < sp.first || raw >= sp.sealed_end {
            return Err(self.not_sealed());
        }
        sp.list
            .find(raw)
            .and_then(|p| sp.list.get(p).map(|e| (p, e)))
            .ok_or_else(|| self.not_sealed())
    }

    /// The line holding sealed row `row` and the row's index inside it, from exact counts.
    pub(crate) fn line_at_row(
        &self,
        width: u16,
        row: u64,
        cache: &mut BlockCache,
    ) -> Result<Option<(LineId, u32)>, ReadError> {
        let width = width.max(1);
        let Some((hit, b0)) = self.read(width, Some(&mut *cache), |st, eff| {
            st.find(row, eff).map(|h| (h, eff.b0))
        })?
        else {
            return Ok(None);
        };
        let Some(e) = self.space.list.get(b0.saturating_add(hit.b)) else {
            return Ok(None);
        };
        let from = if hit.b == 0 {
            usize::try_from(self.space.first.saturating_sub(e.start)).unwrap_or(0)
        } else {
            0
        };
        let at = self
            .naive
            .line_at(e, from, row.saturating_sub(hit.before), width, cache)?;
        Ok(at.map(|(i, k)| {
            let id = e.start.saturating_add(u64::try_from(i).unwrap_or(0));
            (id_of(id), k)
        }))
    }
}

impl SealedRows for IndexedRows<'_, '_> {
    fn sealed_rows(&self, width: u16, cache: &mut BlockCache) -> Result<Rows, ReadError> {
        self.read(width, Some(cache), |st, eff| st.total(eff))
    }

    fn row_of_pos(&self, width: u16, pos: Pos, cache: &mut BlockCache) -> Result<Rows, ReadError> {
        let (sp, width) = (self.space, width.max(1));
        let id = pos.line.get();
        if id < sp.first {
            return Ok(Rows {
                rows: 0,
                exact: true,
            });
        }
        let (p, entry) = self.block_of(pos.line)?;
        let (before, base, in_zero) = self.read(width, Some(&mut *cache), |st, eff| {
            (
                st.before(p.saturating_sub(eff.b0), eff),
                eff.base,
                p == eff.b0,
            )
        })?;
        let k = usize::try_from(id.saturating_sub(entry.start)).unwrap_or(usize::MAX);
        let mut inside = sp.rows_before(entry, k, width, cache)?;
        if in_zero {
            inside = inside.saturating_sub(base);
        }
        let mut rows = before.rows.saturating_add(inside);
        if pos.off > 0 {
            let got = sp.line_free(id, cache)?.ok_or_else(|| self.not_sealed())?;
            rows = rows.saturating_add(u64::from(super::space::cell_place(&got, width, pos.off).0));
        }
        Ok(Rows {
            rows,
            exact: before.exact,
        })
    }

    fn guess_pos_at_row(
        &self,
        width: u16,
        row: u64,
        cache: &mut BlockCache,
    ) -> Result<Option<RowGuess>, ReadError> {
        let width = width.max(1);
        let Some((hit, b0)) = self.read(width, Some(&mut *cache), |st, eff| {
            st.find(row, eff).map(|h| (h, eff.b0))
        })?
        else {
            return Ok(None);
        };
        let Some(e) = self.space.list.get(b0.saturating_add(hit.b)) else {
            return Ok(None);
        };
        let from = if hit.b == 0 {
            usize::try_from(self.space.first.saturating_sub(e.start)).unwrap_or(0)
        } else {
            0
        };
        self.naive.guess_in(
            e,
            from,
            hit.before,
            row.saturating_sub(hit.before),
            hit.block_exact,
            hit.all_exact,
            width,
            cache,
        )
    }

    fn line_rows(
        &self,
        width: u16,
        line: LineId,
        cache: &mut BlockCache,
    ) -> Result<u32, ReadError> {
        self.naive.line_rows(width, line, cache)
    }

    fn block_span(&self, width: u16, line: LineId) -> Result<Option<BlockSpan>, ReadError> {
        let sp = self.space;
        let raw = line.get();
        if raw < sp.first || raw >= sp.sealed_end {
            return Ok(None);
        }
        let Some((p, e)) = sp
            .list
            .find(raw)
            .and_then(|p| sp.list.get(p).map(|e| (p, e)))
        else {
            return Ok(None);
        };
        let (first, end) = (id_of(e.start), id_of(e.end()));
        self.read(width, None, |st, eff| {
            let b = p.checked_sub(eff.b0)?;
            if b == 0 && eff.hidden > 0 {
                return None;
            }
            let rows = st.tree.v.get(b).copied()?;
            Some(BlockSpan {
                first,
                end,
                rows,
                exact: st.slots.get(b)?.exact,
            })
        })
    }

    fn refine(
        &self,
        width: u16,
        line: LineId,
        cache: &mut BlockCache,
        budget_bytes: usize,
    ) -> Result<bool, ReadError> {
        let (sp, width) = (self.space, width.max(1));
        let (p, e) = self.block_of(line)?;
        let seen = {
            let mut st = lock(&sp.index.state);
            st.sync(sp.list, sp.view_id, sp.first, width, false)
                .then(|| {
                    (
                        st.generation,
                        sp.list
                            .front_ord()
                            .saturating_add(u64::try_from(p).unwrap_or(0)),
                    )
                })
        };
        let s = scan_counted(
            &e.block,
            sp.codec,
            cache,
            width,
            budget_bytes.min(REFINE_MAX_BYTES),
        );
        if let Some((generation, ord)) = seen {
            lock(&sp.index.state).apply(generation, ord, e.block.memo(), s.state);
        }
        Ok(matches!(s.state, WidthState::Exact { .. }))
    }
}

/// Scans blocks of `view` from the first not exact, reporting to its shared index. Only the
/// engine's maintenance (`owner`) may change the index width; every other caller at another
/// width scans into the block memos alone.
pub(crate) fn advance_view(
    view: &HistoryView,
    codec: &dyn BlockCodec,
    cache: &mut BlockCache,
    width: u16,
    step: WidthStep,
    owner: bool,
) -> WidthProgress {
    view.index.advance(
        &view.list,
        view.id,
        view.first_line,
        codec,
        cache,
        width,
        step,
        owner,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::block::{Block, LineFlags};
    use proptest::prelude::*;

    fn entry(start: u64, cells: &[u32]) -> Entry {
        let block = Block::from_raw_parts(
            Vec::new(),
            cells.to_vec(),
            vec![LineFlags::empty(); cells.len()],
            0,
        );
        Entry {
            block: Arc::new(block),
            start,
            born: 0,
        }
    }

    /// Blocks of the given line counts, ten cells per line, from line id `start`.
    fn list(counts: &[usize], start: u64) -> BlockList {
        let (mut l, mut at) = (BlockList::default(), start);
        for &n in counts {
            l.push_back(entry(at, &vec![10; n]));
            at = at.saturating_add(n as u64);
        }
        l
    }

    fn eff(list: &BlockList, first: u64) -> Eff {
        let b0 = list.find(first).unwrap_or(list.len());
        let e = list.get(b0).map_or((0, 0), |e| (e.start, e.end()));
        Eff {
            b0,
            hidden: first.saturating_sub(e.0),
            shown0: e.1.saturating_sub(first),
            base: 0,
        }
    }

    fn synced(list: &BlockList, first: u64, width: u16) -> State {
        let mut st = State::default();
        assert!(st.sync(list, 0, first, width, true));
        st
    }

    proptest! {
        /// Catches: a node sum off by one after a push, a set, a front drop or a truncation.
        #[test]
        fn the_fenwick_tree_matches_plain_prefix_sums(
            ops in prop::collection::vec((0u8..4, 0usize..40, 1u64..1000), 1..60)
        ) {
            let (mut f, mut plain): (Fenwick, Vec<u64>) = (Fenwick::default(), Vec::new());
            for (op, i, x) in ops {
                match op {
                    0 => { f.push(x); plain.push(x); }
                    1 if !plain.is_empty() => { let k = i % plain.len(); f.set(k, x); plain[k] = x; }
                    2 => { let k = i % (plain.len() + 1); f.drop_front(k); plain.drain(..k); }
                    _ => { let k = i % (plain.len() + 1); f.truncate(k); plain.truncate(k); }
                }
                let mut sum = 0;
                for k in 0..=plain.len() {
                    prop_assert_eq!(f.prefix(k), sum);
                    if k < plain.len() { sum += plain[k]; }
                }
                for target in [0, 1, sum / 2, sum, sum + 1] {
                    let want = (0..=plain.len()).rev().find(|&k| plain[..k].iter().sum::<u64>() <= target).unwrap();
                    prop_assert_eq!(f.upper(target), want);
                }
            }
        }
    }

    /// Catches: a lower bound above the true rows, or one that ignores the lines.
    #[test]
    fn a_block_is_estimated_by_the_larger_of_its_lines_and_its_cells_over_the_width() {
        let l = list(&[4, 1], 0);
        let st = synced(&l, 0, 4);
        let e = eff(&l, 0);
        // 40 cells at width 4 take 10 rows, 10 cells take 3
        assert_eq!(
            st.total(&e),
            Rows {
                rows: 13,
                exact: false
            }
        );
        let wide = synced(&l, 0, 100);
        assert_eq!(wide.total(&e).rows, 5, "one row per line at least");
    }

    /// Catches: zero-line blocks stalling the descent, a wholly hidden first block counted, and
    /// line ids near `u64::MAX` overflowing.
    #[test]
    fn zero_line_blocks_hidden_blocks_and_huge_ids_are_handled() {
        let start = u64::MAX - 20;
        let l = list(&[3, 0, 4, 0, 5], start);
        let first = start + 3; // block 0 wholly hidden
        let st = synced(&l, first, 10);
        let e = eff(&l, first);
        assert_eq!(
            e.b0, 2,
            "blocks before the one holding `first` are not tracked"
        );
        assert_eq!(st.total(&e).rows, 9);
        let hit = st.find(4, &e).expect("inside");
        assert_eq!(
            (hit.b, hit.before),
            (2, 4),
            "the empty block after block 2 is stepped over"
        );
        assert!(st.find(9, &e).is_none());
        let none = list(&[2, 2], 0);
        let e = eff(&none, 4);
        let st = synced(&none, 4, 10);
        assert_eq!(
            st.total(&e),
            Rows {
                rows: 0,
                exact: true
            }
        );
    }

    /// Catches: slots kept for blocks a prune dropped, ordinals reused after a retreat, and a
    /// replaced block (same ordinal, new identity) read as the old one.
    #[test]
    fn prune_retreat_and_replacement_keep_the_slots_in_step_with_the_list() {
        let mut l = list(&[2, 2, 2, 2], 0);
        let mut st = synced(&l, 0, 10);
        assert_eq!(st.slots.len(), 4);
        l.pop_front();
        assert!(st.sync(&l, 1, 2, 10, true));
        assert_eq!((st.head, st.slots.len()), (1, 3));
        let gen = st.generation;
        l.pop_back();
        l.push_back(entry(6, &[10, 10, 10]));
        assert!(st.sync(&l, 2, 2, 10, true));
        assert_eq!(st.slots.len(), 3);
        assert!(st.generation != gen, "a truncation starts a new generation");
        assert!(st.same(&l, 0, 2), "the new block is tracked");
        assert_eq!(st.total(&eff(&l, 2)).rows, 7);
        while l.pop_front().is_some() {}
        assert!(st.sync(&l, 3, 12, 10, true));
        assert_eq!(st.slots.len(), 0);
    }

    /// Catches: an old view changing the index, a width the engine does not own resetting it,
    /// and a scan result for an old generation or another block being stored.
    #[test]
    fn stale_views_foreign_widths_and_stale_results_never_change_the_index() {
        let l = list(&[3, 3], 0);
        let mut st = State::default();
        assert!(st.sync(&l, 5, 0, 10, true));
        assert!(!st.sync(&l, 4, 0, 10, true), "an older view is refused");
        assert!(!st.sync(&l, 5, 0, 20, false), "a foreign width is refused");
        assert_eq!(st.width, 10);
        let (gen, memo) = (st.generation, Arc::clone(&st.slots.front().unwrap().memo));
        assert!(st.sync(&l, 6, 0, 20, true), "the owner may change it");
        assert!(st.generation != gen);
        st.apply(gen, st.head, &memo, WidthState::Exact { rows: 9 });
        assert_eq!(
            st.exact_count, 0,
            "a result of the old generation is dropped"
        );
        st.apply(
            st.generation,
            st.head,
            &st.slots.get(1).unwrap().memo.clone(),
            WidthState::Exact { rows: 9 },
        );
        assert_eq!(st.exact_count, 0, "a result for another block is dropped");
        st.apply(st.generation, st.head, &memo, WidthState::Exact { rows: 7 });
        assert_eq!((st.exact_count, st.cursor), (1, 1));
        assert_eq!(
            st.total(&eff(&l, 0)),
            Rows {
                rows: 7 + 3,
                exact: false
            }
        );
    }

    /// Catches: a corrupt block (final with one row per line, below its estimate) leaving the
    /// tree and the exact count out of step.
    #[test]
    fn a_final_count_below_the_estimate_is_applied_as_a_signed_change() {
        let l = list(&[2, 2], 0);
        let mut st = synced(&l, 0, 1);
        let memo = Arc::clone(&st.slots.front().unwrap().memo);
        assert_eq!(
            st.total(&eff(&l, 0)).rows,
            20,
            "width 1: two cells per row at best"
        );
        st.apply(st.generation, st.head, &memo, WidthState::Exact { rows: 2 });
        assert_eq!(
            st.total(&eff(&l, 0)),
            Rows {
                rows: 12,
                exact: false
            }
        );
    }
}
