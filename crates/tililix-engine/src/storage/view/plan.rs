//! `Screen::plan_view`: decides the segments of a window.

use std::collections::BTreeMap;

use super::{HeldRow, LivePlan, SealedStart, Segment, ViewPlan, ViewTop, MAX_PLAN_COPY};
use crate::storage::anchor::Place;
use crate::storage::freeze::{id_of, FrozenLine};
use crate::storage::grid::{Row, RowFlags};
use crate::storage::ids::{Gen, RowKey, RowUid};
use crate::storage::line_api::{line_rows, LineText};
use crate::storage::screen::Screen;
use crate::storage::stamp::changed_since;
use crate::storage::Cell;

/// Rows of `l` at `width`.
fn rows_of(l: &FrozenLine, width: u16) -> u32 {
    line_rows(&LineText::from(l), width)
}

fn clamp16(n: u64) -> u16 {
    u16::try_from(n).unwrap_or(u16::MAX)
}

impl Screen {
    /// Plans a window of `window_rows` rows: where it starts, which live rows the renderer can
    /// keep (`held` rows unchanged since their stamp, or since `seen` when older), and the text
    /// the fill needs. A window beyond 64 grid heights is clamped.
    pub fn plan_view(
        &mut self,
        top: ViewTop,
        window_rows: u16,
        held: &[HeldRow],
        seen: Gen,
    ) -> ViewPlan {
        let size = self.size();
        let width = size.cols.max(1);
        let window = window_rows.min(size.rows.saturating_mul(64));
        let mut plan = ViewPlan {
            width,
            window,
            segments: Vec::new(),
        };
        if window == 0 {
            return plan;
        }
        let held: BTreeMap<u64, Gen> = held.iter().map(|h| (h.uid.get(), h.stamp)).collect();
        let place = match top {
            ViewTop::Follow => None,
            ViewTop::At(a) => self.anchors.entry(a).and_then(|e| e.place),
        };
        match place {
            None => self.plan_follow(&mut plan, &held, seen),
            Some(p) => self.plan_at(&mut plan, p, &held, seen),
        }
        plan
    }

    /// Keeps a held row unchanged since its stamp, copies any other.
    fn decide(
        key: RowKey,
        uid: RowUid,
        changed_at: u64,
        flags: RowFlags,
        cells: &[Cell],
        held: &BTreeMap<u64, Gen>,
        seen: Gen,
    ) -> LivePlan {
        let keep = held
            .get(&uid.get())
            .is_some_and(|stamp| !changed_since(changed_at, Gen(stamp.0.min(seen.0))));
        if keep {
            LivePlan::Keep(uid, key)
        } else {
            LivePlan::Copy {
                uid,
                key,
                changed_at,
                flags,
                cells: cells.to_vec(),
            }
        }
    }

    fn decide_pending(key: RowKey, row: &Row, held: &BTreeMap<u64, Gen>, seen: Gen) -> LivePlan {
        Self::decide(
            key,
            row.uid(),
            row.changed_at(),
            row.flags(),
            row.cells(),
            held,
            seen,
        )
    }

    /// The key of every pending row, then of every live row, in walk order. One pass under the
    /// lock: O(pending + rows).
    fn unsealed_keys(&self) -> Vec<RowKey> {
        let mut keys = Vec::with_capacity(
            self.pending
                .len()
                .saturating_add(usize::from(self.size().rows)),
        );
        self.walk_all(|w| {
            keys.push(RowKey {
                line: w.line,
                start: w.start,
            });
            true
        });
        keys
    }

    /// Pending rows from ring index `from`, then live rows from row `live_from`, at most `max`.
    /// Each row carries its key, which costs one walk over the unsealed rows.
    fn unsealed_rows(
        &self,
        from: usize,
        live_from: u16,
        max: usize,
        held: &BTreeMap<u64, Gen>,
        seen: Gen,
    ) -> Vec<LivePlan> {
        let keys = self.unsealed_keys();
        let fallback = RowKey {
            line: self.frozen.frozen_end(),
            start: 0,
        };
        let key_at = |i: usize| keys.get(i).copied().unwrap_or(fallback);
        let mut out: Vec<LivePlan> = self
            .pending
            .iter()
            .enumerate()
            .skip(from)
            .take(max)
            .map(|(i, r)| Self::decide_pending(key_at(i), r, held, seen))
            .collect();
        for row in live_from..self.size().rows {
            if out.len() >= max {
                break;
            }
            if let Some(r) = self.grid.live_row(row) {
                let at = self.pending.len().saturating_add(usize::from(row));
                out.push(Self::decide(
                    key_at(at),
                    r.uid,
                    r.changed_at,
                    r.flags,
                    r.cells,
                    held,
                    seen,
                ));
            }
        }
        out
    }

    /// A stored line by raw id, the open one included.
    fn stored_line(&self, raw: u64) -> Option<FrozenLine> {
        let f = &self.frozen;
        if raw == f.frozen_end().get() {
            f.open_line()
        } else {
            f.line(id_of(raw))?.ok()
        }
    }

    fn has_sealed(&self) -> bool {
        self.frozen.first_line() < self.frozen.sealed_end()
    }

    fn plan_follow(&mut self, plan: &mut ViewPlan, held: &BTreeMap<u64, Gen>, seen: Gen) {
        let width = plan.width;
        let window = usize::from(plan.window);
        let pend = self.pending.len();
        let total = pend.saturating_add(usize::from(self.size().rows));
        let skip = total.saturating_sub(window);
        let (from, live_from) = if skip <= pend {
            (skip, 0)
        } else {
            (
                pend,
                clamp16(u64::try_from(skip.saturating_sub(pend)).unwrap_or(u64::MAX)),
            )
        };
        let live = self.unsealed_rows(from, live_from, usize::MAX, held, seen);
        let need = u64::try_from(window.saturating_sub(live.len())).unwrap_or(0);
        let (sealed_end, end) = (
            self.frozen.sealed_end().get(),
            self.frozen.frozen_end().get(),
        );
        let (mut lines, mut gathered, mut bytes, mut capped) = (Vec::new(), 0_u64, 0_usize, false);
        for raw in (sealed_end..=end).rev() {
            if gathered >= need {
                break;
            }
            let Some(l) = self.stored_line(raw) else {
                continue;
            };
            bytes = bytes.saturating_add(l.text.len());
            if bytes > MAX_PLAN_COPY {
                capped = true;
                break;
            }
            gathered = gathered.saturating_add(u64::from(rows_of(&l, width)));
            lines.push(l);
        }
        lines.reverse();
        let shown = gathered.min(need);
        let rest = need.saturating_sub(shown);
        if rest > 0 {
            if !capped && self.has_sealed() {
                let snap = self.history();
                plan.segments.push(Segment::Sealed {
                    snap,
                    start: SealedStart::Last,
                    rows: clamp16(rest),
                });
            } else {
                plan.segments.push(Segment::Blank(clamp16(rest)));
            }
        }
        if !lines.is_empty() {
            plan.segments.push(Segment::Copied {
                lines,
                skip: u32::try_from(gathered.saturating_sub(shown)).unwrap_or(u32::MAX),
                rows: clamp16(shown),
            });
        }
        plan.segments.push(Segment::Live(live));
    }

    fn plan_at(&mut self, plan: &mut ViewPlan, place: Place, held: &BTreeMap<u64, Gen>, seen: Gen) {
        let (width, window) = (plan.width, plan.window);
        let max = usize::from(window);
        match place {
            Place::Live { uid, .. } => {
                let row = (0..self.size().rows)
                    .find(|&r| self.grid.live_row(r).is_some_and(|x| x.uid == uid));
                match row {
                    Some(r) => {
                        let live = self.unsealed_rows(self.pending.len(), r, max, held, seen);
                        plan.segments.push(Segment::Live(live));
                    }
                    None => self.plan_follow(plan, held, seen),
                }
            }
            Place::Pending { uid, .. } => {
                let at = self.pending.iter().position(|r| r.uid() == uid);
                match at {
                    Some(i) => {
                        let live = self.unsealed_rows(i, 0, max, held, seen);
                        plan.segments.push(Segment::Live(live));
                    }
                    None => self.plan_follow(plan, held, seen),
                }
            }
            Place::Frozen(pos) => {
                let (sealed_end, end) = (
                    self.frozen.sealed_end().get(),
                    self.frozen.frozen_end().get(),
                );
                let mut skip = 0_u32;
                let start_tail = if pos.line.get() < sealed_end {
                    let snap = self.history();
                    plan.segments.push(Segment::Sealed {
                        snap,
                        start: SealedStart::From {
                            line: pos.line,
                            off: pos.off,
                        },
                        rows: window,
                    });
                    sealed_end
                } else {
                    if let Some(l) = self.stored_line(pos.line.get()) {
                        skip = crate::storage::line_api::row_before(
                            &LineText::from(&l),
                            width,
                            pos.off,
                        );
                    }
                    pos.line.get()
                };
                let (mut lines, mut gathered, mut bytes) = (Vec::new(), 0_u64, 0_usize);
                for raw in start_tail..=end {
                    if gathered >= u64::from(window).saturating_add(u64::from(skip)) {
                        break;
                    }
                    let Some(l) = self.stored_line(raw) else {
                        continue;
                    };
                    bytes = bytes.saturating_add(l.text.len());
                    if bytes > MAX_PLAN_COPY {
                        break;
                    }
                    gathered = gathered.saturating_add(u64::from(rows_of(&l, width)));
                    lines.push(l);
                }
                if !lines.is_empty() {
                    plan.segments.push(Segment::Copied {
                        lines,
                        skip,
                        rows: window,
                    });
                }
                let live = self.unsealed_rows(0, 0, max, held, seen);
                plan.segments.push(Segment::Live(live));
            }
        }
    }
}
