//! Prune, retreat and the reverse line cursor of the frozen store.

use super::store::{id_of, Frozen, FrozenLine};
use super::tail::OpenTail;
use super::FreezeReport;
use crate::storage::history::{prune_plan, Entry, PruneCaps, ReadError};
use crate::storage::ids::LineId;
use crate::sync::Arc;

/// What a prune removed.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Pruned {
    /// Raw id of the oldest line before.
    pub old_first: u64,
    /// Raw id of the oldest line now.
    pub new_first: u64,
    /// Sealed blocks dropped.
    pub blocks: usize,
}

impl Frozen {
    /// Lines kept: closed lines from the oldest kept to the newest.
    pub fn lines(&self) -> u64 {
        self.next_line.saturating_sub(self.first_line)
    }

    #[inline]
    fn prune_due(&self, caps: PruneCaps) -> bool {
        caps.max_lines.is_some_and(|m| self.lines() > m) || self.stored > caps.max_stored_bytes
    }

    /// Enforces the caps. Never edits the open tail: lines the line cap hides there stay
    /// resident until the tail seals.
    pub fn prune(&mut self, caps: PruneCaps) -> Option<Pruned> {
        if !self.prune_due(caps) {
            return None;
        }
        let front = self
            .blocks
            .iter()
            .map(|e| (e.end(), e.block.resident_bytes()));
        let plan = prune_plan(self.first_line, self.next_line, self.stored, caps, front);
        let old_first = self.first_line;
        let at = self.publisher.next_id();
        for _ in 0..plan.blocks_dropped {
            if let Some(e) = self.blocks.pop_front() {
                let bytes = e.block.resident_bytes();
                self.stored = self.stored.saturating_sub(bytes);
                self.publisher.held.left(e.born, at, bytes);
            }
        }
        self.raw
            .forget_before(self.blocks.first().map_or(self.sealed_end, |e| e.start));
        self.first_line = plan.new_first.max(self.first_line);
        let changed = self.first_line != old_first;
        if changed || plan.blocks_dropped > 0 {
            self.publish();
        }
        changed.then_some(Pruned {
            old_first,
            new_first: self.first_line,
            blocks: plan.blocks_dropped,
        })
    }

    /// ED3 and RIS: drops every block, the tail and the open line; ids go on from `next` (raw).
    /// Every snapshot is revoked at once (the clear epoch moves), and the view is republished.
    pub(crate) fn clear(&mut self, next: u64) {
        let at = self.publisher.next_id();
        while let Some(e) = self.blocks.pop_front() {
            self.publisher
                .held
                .left(e.born, at, e.block.resident_bytes());
        }
        self.stored = 0;
        self.raw.clear();
        let limits = *self.tail.limits();
        self.tail = OpenTail::new(limits, self.tail.core_key());
        self.first_line = next;
        self.next_line = next;
        self.sealed_end = next;
        self.tail_epoch = self.tail_epoch.saturating_add(1);
        self.publisher.bump_clear_epoch();
        self.publisher.held.revoke_all();
        self.publish();
    }
}

/// What a retreat did.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Retreated {
    /// Where the stored lines now end (and the open line starts).
    pub to: LineId,
    /// The requested cut was inside a corrupt block, which was dropped whole.
    pub clamped: bool,
    /// Stored lines removed.
    pub removed: u64,
}

/// Closed lines newest first; a corrupt block yields one `Err` and is skipped.
pub struct RevLines<'a> {
    frozen: &'a Frozen,
    next: u64,
    cached: Option<(usize, Vec<FrozenLine>)>,
}

impl Iterator for RevLines<'_> {
    type Item = Result<FrozenLine, ReadError>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.next <= self.frozen.first_line {
            return None;
        }
        let raw = self.next.checked_sub(1)?;
        if raw >= self.frozen.sealed_end {
            self.next = raw;
            return self.frozen.tail_line(raw).map(Ok);
        }
        let idx = self.frozen.blocks.find(raw)?;
        let entry = self.frozen.blocks.get(idx)?;
        if self.cached.as_ref().map(|c| c.0) != Some(idx) {
            match self.frozen.decode_block_lines(entry) {
                Ok(lines) => self.cached = Some((idx, lines)),
                Err(e) => {
                    self.next = entry.start.max(self.frozen.first_line);
                    return Some(Err(e));
                }
            }
        }
        self.next = raw;
        let (_, lines) = self.cached.as_ref()?;
        let local = usize::try_from(raw.saturating_sub(entry.start)).ok()?;
        lines.get(local).cloned().map(Ok)
    }
}

impl Frozen {
    /// Closed lines from the newest down to the oldest kept; the open line is not included.
    pub fn rev_lines(&self) -> RevLines<'_> {
        RevLines {
            frozen: self,
            next: self.next_line,
            cached: None,
        }
    }

    fn decode_block_lines(&self, e: &Entry) -> Result<Vec<FrozenLine>, ReadError> {
        let corrupt = ReadError::Corrupt {
            first_line: id_of(e.start),
            end_line: id_of(e.end()),
        };
        let d = e.block.decode(&*self.codec).map_err(|_| corrupt)?;
        let count = e.block.line_count();
        let mut out = Vec::new();
        out.try_reserve_exact(count).map_err(|_| corrupt)?;
        for i in 0..count {
            let l = d.line(i).ok_or(corrupt)?;
            out.push(FrozenLine {
                id: id_of(e.start.saturating_add(u64::try_from(i).unwrap_or(u64::MAX))),
                text: l.text.to_owned(),
                cells: l.cells,
                flags: l.flags,
                runs: l.styled_runs(),
            });
        }
        Ok(out)
    }

    /// Removes every line `>= to` and the open line, then reopens `prefix` (a partial line that
    /// gets id `to`). The cut moves to the start of a corrupt block that contains it. Bumps the
    /// tail epoch and republishes; blocks that left are reported to the held-memory registry.
    pub fn retreat_to(&mut self, to: LineId, prefix: Option<&FrozenLine>) -> Retreated {
        self.cut_to(to, prefix, true)
    }

    /// Raw id one past the newest closed line.
    pub(crate) fn next_line_raw(&self) -> u64 {
        self.next_line
    }

    /// Appends `n` empty hard lines to the stored tail (a truncate that keeps the rows).
    pub(crate) fn push_blank_hard_lines(&mut self, n: u64) {
        let mut rep = FreezeReport::default();
        for _ in 0..n {
            self.tail.push_blank_hard(&mut rep);
        }
        let before = rep.lines_closed;
        self.next_line = self.next_line.saturating_add(before);
        self.advance(&mut rep, before);
    }

    /// Drops the unfinished line alone: its cells went back to the live grid. No closed line
    /// changes, so the tail epoch and the published view stay as they are.
    pub fn drop_open_line(&mut self) {
        if self.tail.has_open_line() {
            self.cut_to(id_of(self.next_line), None, false);
        }
    }

    /// The shared cut: `bump` is false only when `to` is `next_line` (no closed line leaves).
    fn cut_to(&mut self, to: LineId, prefix: Option<&FrozenLine>, bump: bool) -> Retreated {
        let mut to = to.get().clamp(self.first_line, self.next_line);
        let was = self.next_line;
        let mut clamped = false;
        let mut kept: Vec<FrozenLine> = Vec::new();
        if to >= self.sealed_end {
            for raw in self.sealed_end..to {
                if let Some(l) = self.tail_line(raw) {
                    kept.push(l);
                }
            }
        } else {
            let at = self.publisher.next_id();
            while self.blocks.last().is_some_and(|e| e.end() > to) {
                let Some(e) = self.blocks.pop_back() else {
                    break;
                };
                self.stored = self.stored.saturating_sub(e.block.resident_bytes());
                self.publisher
                    .held
                    .left(e.born, at, e.block.resident_bytes());
                if e.start < to {
                    match self.decode_block_lines(&e) {
                        Ok(lines) => {
                            let n =
                                usize::try_from(to.saturating_sub(e.start)).unwrap_or(usize::MAX);
                            kept = lines.into_iter().take(n).collect();
                        }
                        Err(_) => {
                            self.corrupt_blocks = self.corrupt_blocks.saturating_add(1);
                            to = e.start;
                            clamped = true;
                        }
                    }
                }
                self.sealed_end = e.start;
            }
        }
        self.raw.forget_from(self.sealed_end);
        let limits = *self.tail.limits();
        self.tail = OpenTail::new(limits, self.tail.core_key());
        let mut rep = FreezeReport::default();
        for l in &kept {
            self.tail.push_decoded(l, &mut rep);
        }
        if let Some(p) = prefix {
            self.tail.reopen(p, &mut rep);
        }
        self.next_line = to;
        let closed = rep.lines_closed;
        self.advance(&mut rep, closed);
        self.first_line = self.first_line.min(to);
        if bump {
            self.tail_epoch = self.tail_epoch.saturating_add(1);
            self.publish();
        }
        Retreated {
            to: id_of(to),
            clamped,
            removed: was.saturating_sub(to),
        }
    }

    /// Invariants of the store: `first <= sealed_end <= next`, contiguous blocks, `stored` equals
    /// the sum of block sizes. Returns the first violated one.
    pub fn check(&self) -> Result<(), &'static str> {
        let mut at = self.blocks.first().map_or(self.sealed_end, |e| e.start);
        let mut sum = 0_u64;
        for e in self.blocks.iter() {
            if e.start != at {
                return Err("blocks are not contiguous");
            }
            at = e.end();
            sum = sum.saturating_add(e.block.resident_bytes());
        }
        if at != self.sealed_end {
            return Err("sealed_end is not the end of the last block");
        }
        if sum != self.stored {
            return Err("stored bytes drifted");
        }
        if !(self.first_line <= self.next_line && self.sealed_end <= self.next_line) {
            return Err("line ids out of order");
        }
        self.check_ledger()
    }

    /// Test seam: starts an empty stage at line-end offset `cut`, as if that many staged bytes had
    /// passed since the stage last emptied. A stage that holds lines is left alone.
    #[doc(hidden)]
    pub fn debug_age_stage(&mut self, cut: u32) {
        self.tail.debug_age_stage(cut);
    }

    /// Test seam: replaces block `i` by one whose payload does not decode.
    #[doc(hidden)]
    pub fn debug_corrupt_block(&mut self, i: usize) {
        if let Some(e) = self.blocks.get(i).cloned() {
            let bad = e.block.corrupted_copy();
            self.blocks.replace(
                i,
                Entry {
                    block: Arc::new(bad),
                    ..e
                },
            );
        }
    }
}
