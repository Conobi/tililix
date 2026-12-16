//! `truncate_tail`: cut the stored lines back for a prompt that redraws itself.

use crate::storage::freeze::id_of;
use crate::storage::ids::LineId;
use crate::storage::notice::NoticeKind;
use crate::storage::screen::live::LiveLines;
use crate::storage::screen::Screen;

/// Lines one truncate removes at most.
pub const TRUNCATE_MAX_LINES: u64 = 16_384;
/// Text bytes one truncate removes at most.
pub const TRUNCATE_MAX_BYTES: u64 = 16 << 20;

/// What a truncate did.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct TruncateReport {
    /// Stored lines removed (blank replacements not counted).
    pub lines_removed: u64,
    /// Set when the bound or a corrupt block moved the cut; the stored lines now end here.
    pub clamped_to: Option<LineId>,
}

impl Screen {
    /// Removes the stored lines `>= from`. Stored lines only: the open line and the live grid
    /// are the caller's. At most [`TRUNCATE_MAX_LINES`] lines and [`TRUNCATE_MAX_BYTES`] of text
    /// go; an older `from` is clamped (`clamped_to`). With `keep_blank` one blank hard line per
    /// removed row (at the current width) takes their place, so the viewport does not jump.
    /// The screen must be settled (no pending rows).
    pub fn truncate_tail(&mut self, from: LineId, keep_blank: bool) -> TruncateReport {
        let end = self.frozen.next_line_raw();
        let first = self.frozen.first_line().get();
        let mut to = from.get().clamp(first, end);
        if to >= end {
            return TruncateReport {
                lines_removed: 0,
                clamped_to: None,
            };
        }
        let (mut bytes, mut rows) = (0_u64, 0_u64);
        let cols = u32::from(self.size().cols).max(1);
        let mut lowest = end;
        for item in self.frozen.rev_lines() {
            let Ok(line) = item else { break };
            let raw = line.id.get();
            if raw < to || end.saturating_sub(raw) > TRUNCATE_MAX_LINES {
                break;
            }
            bytes = bytes.saturating_add(line.text.len() as u64);
            if bytes > TRUNCATE_MAX_BYTES {
                break;
            }
            rows = rows.saturating_add(u64::from(line.cells.div_ceil(cols).max(1)));
            lowest = raw;
        }
        let clamped = lowest > to;
        to = lowest;
        if to >= end {
            return TruncateReport {
                lines_removed: 0,
                clamped_to: clamped.then(|| id_of(to)),
            };
        }
        let cut = self.frozen.retreat_to(id_of(to), None);
        let clamped_to = (clamped || cut.clamped).then_some(cut.to);
        if keep_blank {
            let blanks = if cut.clamped { cut.removed } else { rows };
            self.frozen
                .push_blank_hard_lines(blanks.min(TRUNCATE_MAX_LINES));
        }
        self.lines = LiveLines {
            first: self.frozen.frozen_end(),
            prefix_cells: self.frozen.open_cells(),
        };
        self.grid.bump_live_epoch();
        // Anchors, once they exist, move to the cut here.
        self.post(NoticeKind::Thawed, cut.to.get(), end);
        TruncateReport {
            lines_removed: end.saturating_sub(cut.to.get()),
            clamped_to,
        }
    }
}
