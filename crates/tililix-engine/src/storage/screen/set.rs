//! Both screens and the tables they share, plus the mark-and-sweep driver.

use super::Screen;
use crate::storage::batch::{MaintainBudget, MaintainReport};
use crate::storage::budget::TableBudgets;
use crate::storage::grid::{Size, SizeError, Stats};
use crate::storage::resize::{CursorTrack, PromptRedraw, ResizeError, ResizeOpts, ResizeReport};
use crate::storage::screen_key::ScreenKey;
use crate::storage::tables::{Marks, SweepOutcome, Tables};
use crate::storage::usage::MemoryUsage;

/// The primary and alternate screens, which one is active, and the shared tables. Only one screen
/// is ever written at a time; `split_active` hands the writer both halves it needs.
pub struct ScreenSet {
    primary: Screen,
    alternate: Screen,
    active: ScreenKey,
    tables: Tables,
}

impl ScreenSet {
    /// Two blank screens of `size` (history on for the primary), the primary active.
    pub fn new(size: Size, budgets: TableBudgets, seed: u64) -> Result<ScreenSet, SizeError> {
        let tables = Tables::new(budgets, seed);
        let mut primary = Screen::new(ScreenKey::Primary, size)?;
        let mut alternate = Screen::new(ScreenKey::Alternate, size)?;
        // The freeze palette hashes with the live tables' key, so a style's core is computed once.
        primary.set_core_key(tables.core_key());
        alternate.set_core_key(tables.core_key());
        Ok(ScreenSet {
            primary,
            alternate,
            active: ScreenKey::Primary,
            tables,
        })
    }

    /// The screen the host writes to.
    pub fn active_key(&self) -> ScreenKey {
        self.active
    }

    /// A screen by name.
    pub fn get(&self, key: ScreenKey) -> &Screen {
        match key {
            ScreenKey::Primary => &self.primary,
            ScreenKey::Alternate => &self.alternate,
        }
    }

    /// A screen by name, mutably.
    pub fn get_mut(&mut self, key: ScreenKey) -> &mut Screen {
        match key {
            ScreenKey::Primary => &mut self.primary,
            ScreenKey::Alternate => &mut self.alternate,
        }
    }

    /// RIS on both screens and the tables (a reset is not a sweep: the rate limit carries on).
    pub fn reset(&mut self) {
        self.primary.reset();
        self.alternate.reset();
        self.tables.reset();
    }

    /// Makes `key` the active screen; entering a different screen bumps its `layout_gen`.
    pub fn switch_to(&mut self, key: ScreenKey) {
        if key != self.active {
            self.active = key;
            self.get_mut(key).bump_layout_gen();
        }
    }

    /// The active screen and the tables, both mutable: the printer writes cells that name table ids.
    pub fn split_active(&mut self) -> (&mut Screen, &mut Tables) {
        let screen = match self.active {
            ScreenKey::Primary => &mut self.primary,
            ScreenKey::Alternate => &mut self.alternate,
        };
        (screen, &mut self.tables)
    }

    /// The active screen, the inactive one and the tables, all mutable: a graphics command on the
    /// active screen may evict from the other.
    pub fn split_pair(&mut self) -> (&mut Screen, &mut Screen, &mut Tables) {
        let (screen, inactive) = match self.active {
            ScreenKey::Primary => (&mut self.primary, &mut self.alternate),
            ScreenKey::Alternate => (&mut self.alternate, &mut self.primary),
        };
        (screen, inactive, &mut self.tables)
    }

    /// The shared tables.
    pub fn tables(&self) -> &Tables {
        &self.tables
    }

    /// The shared tables, mutably (interning a style for a `Fill`).
    pub fn tables_mut(&mut self) -> &mut Tables {
        &mut self.tables
    }

    /// Marks every id both live grids and both pending rings reach: the roots of a sweep.
    /// The marks carry the tables' epoch and version, so they are good only until the next
    /// intern, sweep or reset.
    pub fn marks(&self) -> Marks {
        let mut marks = self.tables.marks();
        self.primary.mark_roots(&mut marks);
        self.alternate.mark_roots(&mut marks);
        marks
    }

    /// Sweeps with marks the caller took: refused (`StaleMarks`) if anything interned since.
    pub fn sweep_with(&mut self, marks: &Marks) -> SweepOutcome {
        self.tables.sweep(marks)
    }

    /// Marks and sweeps in one call, so no intern can come between: the stamps always match. When
    /// no sweep is due the walk is skipped and the tables report why.
    pub fn sweep(&mut self) -> SweepOutcome {
        if !self.tables.sweep_due() {
            let none = self.tables.marks();
            return self.tables.sweep(&none);
        }
        let marks = self.marks();
        self.tables.sweep(&marks)
    }

    /// The counters of both screens and the tables, summed.
    pub fn stats(&self) -> Stats {
        let mut total = self.primary.stats();
        total.add(&self.alternate.stats());
        let tables = self.tables.usage();
        total.chunks_cloned = tables.chunks_cloned;
        total.sweeps = tables.sweeps;
        total
    }

    /// Resizes both screens: the primary with `opts`, the alternate cut and padded, never
    /// reflowed or pulled; then one rate-limited sweep. A refusal changes neither screen.
    pub fn resize(
        &mut self,
        size: Size,
        opts: ResizeOpts,
        tracks: &mut [CursorTrack],
    ) -> Result<ResizeReport, ResizeError> {
        Size::checked(size.rows, size.cols).map_err(|_| ResizeError::TooLarge)?;
        let report = self.primary.resize(&mut self.tables, size, opts, tracks)?;
        let alt = ResizeOpts {
            reflow: false,
            pull_history: false,
            prompt: PromptRedraw::None,
        };
        self.alternate
            .resize(&mut self.tables, size, alt, &mut [])?;
        self.sweep();
        Ok(report)
    }

    /// Freezes pending rows of both screens when due.
    pub fn freeze_pending(&mut self) {
        self.primary.freeze_pending(&self.tables);
        self.alternate.freeze_pending(&self.tables);
    }

    /// Settles both screens (see [`Screen::settle`]).
    pub fn settle(&mut self) {
        self.primary.settle(&self.tables);
        self.alternate.settle(&self.tables);
    }

    /// The host's idle and post-output step: both screens' `maintain`, one rate-limited sweep and the pruning
    /// of table chunks only dead snapshots pin. Ids a caller holds are valid until this call.
    pub fn maintain(&mut self, budget: MaintainBudget) -> MaintainReport {
        let mut report = self.primary.maintain(&self.tables, budget);
        let alt = self.alternate.maintain(&self.tables, budget);
        report.merge(&alt);
        // `sweep` allocates its (empty) marks even when nothing is due: a keystroke-sized feed must not.
        if self.tables.sweep_due() {
            self.sweep();
        }
        self.tables.prune_pinned();
        report
    }

    /// Memory and work counters, never a walk of the cells.
    pub fn usage(&self) -> MemoryUsage {
        let mut usage = MemoryUsage::default();
        usage.set_tables(&self.tables.usage());
        usage.live_grid_bytes = [
            self.primary.grid().footprint_bytes(),
            self.alternate.grid().footprint_bytes(),
        ];
        let rows = self
            .primary
            .pending_len()
            .saturating_add(self.alternate.pending_len());
        usage.pending_rows = u64::try_from(rows).unwrap_or(u64::MAX);
        usage.pending_bytes = self
            .primary
            .pending_bytes()
            .saturating_add(self.alternate.pending_bytes());
        for screen in [&self.primary, &self.alternate] {
            let n = u64::try_from(screen.anchor_count()).unwrap_or(u64::MAX);
            usage.anchors = usage
                .anchors
                .saturating_add(n.saturating_mul(crate::storage::anchor::ANCHOR_BYTES));
            let f = screen.frozen();
            usage.open_tail_bytes = usage.open_tail_bytes.saturating_add(f.open_tail_bytes());
            usage.raw_text_bytes = usage.raw_text_bytes.saturating_add(f.tail_text_bytes());
            for b in f.blocks() {
                usage.sealed_blocks = usage.sealed_blocks.saturating_add(1);
                usage.stored_bytes = usage.stored_bytes.saturating_add(b.resident_bytes());
                usage.raw_text_bytes = usage.raw_text_bytes.saturating_add(b.text_bytes());
                if !b.is_packed() {
                    usage.raw_blocks = usage.raw_blocks.saturating_add(1);
                    usage.raw_bytes = usage
                        .raw_bytes
                        .saturating_add(u64::try_from(b.stored_len()).unwrap_or(u64::MAX));
                }
            }
            usage.lines = usage
                .lines
                .saturating_add(f.frozen_end().get().saturating_sub(f.first_line().get()));
        }
        usage.first_line = self.primary.frozen().first_line().get();
        for screen in [&self.primary, &self.alternate] {
            usage.snapshot_held_bytes = usage
                .snapshot_held_bytes
                .saturating_add(screen.snapshot_held_bytes());
            usage.snapshots_revoked = usage
                .snapshots_revoked
                .saturating_add(screen.snapshots_revoked());
            usage.corrupt_blocks = usage
                .corrupt_blocks
                .saturating_add(screen.frozen().corrupt_blocks());
        }
        usage
    }
}
