//! `Screen::maintain`: the bounded steps the host runs between and after output.

use super::{MaintainBudget, MaintainReport, WorkRemaining, IDLE_FLUSH_LINES, MAINTAIN_SEAL_BYTES};
use crate::storage::line_api::WidthStep;
use crate::storage::screen::Screen;
use crate::storage::tables::Tables;

impl Screen {
    /// Freezes the pending rows, then (idle only) encodes staged lines and compresses raw blocks under the
    /// budget, seals a tail of at least 32 KiB, and recounts snapshot memory. A busy call (`fed_bytes > 0`) only
    /// enforces the raw cap and the stage budget. Both advance the line-width scan within the budget (none when it is 0), at the
    /// screen's column count, and report `WIDTHS` while blocks remain. Never closes an open line.
    pub fn maintain(&mut self, tables: &Tables, budget: MaintainBudget) -> MaintainReport {
        let mut report = MaintainReport::default();
        let idle = budget.fed_bytes == 0;
        let frozen = self.freeze_batch(usize::MAX, tables);
        report.rows_frozen = frozen.rows;
        report.blocks_sealed = frozen.blocks_sealed;
        report.blocks_compressed = frozen.blocks_compressed;
        report.bytes_compressed = frozen.compressed_bytes;
        if idle {
            let r = self.frozen.flush_stage(IDLE_FLUSH_LINES);
            report.lines_encoded = r.lines_encoded;
            report.blocks_sealed = report.blocks_sealed.saturating_add(r.blocks_sealed);
            report.blocks_compressed = report.blocks_compressed.saturating_add(r.blocks_compressed);
            report.bytes_compressed = report.bytes_compressed.saturating_add(r.compressed_bytes);
            self.after_freeze(&r);
            self.frozen.note(&r);
        }
        if self.frozen.tail_closed_payload() >= MAINTAIN_SEAL_BYTES && self.frozen.seal_now() {
            report.blocks_sealed = report.blocks_sealed.saturating_add(1);
        }
        if idle && budget.compress_bytes > 0 {
            let step = self.frozen.compress_raw(budget.effective_compress(), None);
            report.blocks_compressed = report.blocks_compressed.saturating_add(step.blocks);
            report.bytes_compressed = report.bytes_compressed.saturating_add(step.bytes);
            self.grid.stats_mut().blocks_compressed = self
                .grid
                .stats()
                .blocks_compressed
                .saturating_add(step.blocks);
        }
        self.trim_snapshots();
        if budget.width_scan_bytes > 0 {
            let cols = self.grid.size().cols;
            let widths = self.advance_widths(
                cols,
                WidthStep {
                    max_scan_bytes: budget.effective_width_scan(),
                },
            );
            if widths.blocks_done < widths.blocks_total {
                report.work_remaining = report.work_remaining.with(WorkRemaining::WIDTHS);
            }
        }
        if self.frozen.raw_pending_bytes() > 0 {
            report.work_remaining = report.work_remaining.with(WorkRemaining::COMPRESS);
        }
        if self.frozen.staged_lines() > 0 {
            report.work_remaining = report.work_remaining.with(WorkRemaining::STAGE);
        }
        report
    }
}

impl MaintainReport {
    /// Adds another screen's counts and bits.
    pub(crate) fn merge(&mut self, o: &MaintainReport) {
        self.work_remaining = self.work_remaining.with(o.work_remaining);
        self.rows_frozen = self.rows_frozen.saturating_add(o.rows_frozen);
        self.lines_encoded = self.lines_encoded.saturating_add(o.lines_encoded);
        self.blocks_compressed = self.blocks_compressed.saturating_add(o.blocks_compressed);
        self.bytes_compressed = self.bytes_compressed.saturating_add(o.bytes_compressed);
        self.blocks_sealed = self.blocks_sealed.saturating_add(o.blocks_sealed);
    }
}
