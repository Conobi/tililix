//! The Kitty draw list inside `Frame::begin`: resolves under the same lock hold as the rows.

use super::{Frame, FrameRow, RowKind};
use crate::graphics::resolve::ViewLocator;
use crate::graphics::scanner::{placeholder_cell, PlaceholderCell};
use crate::graphics::store::port::Anchor;
use crate::graphics::store::GraphicsState;
use crate::storage::TableSnapshot;

/// The frame's own rows as a view: placeholders come from the cells; anchors are not located
/// (storage's anchors arrive with the readers plan), so only virtual images show.
struct FrameRows<'a> {
    rows: &'a [FrameRow],
    snapshot: Option<&'a TableSnapshot>,
    cell: (u32, u32),
    cols: u16,
    epoch: u64,
}

fn mix(acc: u64, v: u64) -> u64 {
    acc.rotate_left(7).wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ v
}

impl ViewLocator for FrameRows<'_> {
    fn rows(&self) -> u16 {
        u16::try_from(self.rows.len()).unwrap_or(u16::MAX)
    }
    fn cols(&self) -> u16 {
        self.cols
    }
    fn cell_px(&self) -> (u32, u32) {
        self.cell
    }
    fn epoch(&mut self) -> u64 {
        self.epoch
    }
    fn locate(&mut self, _anchor: Anchor) -> Option<(i32, u16)> {
        None
    }
    fn placeholders(&self, row: u16, out: &mut Vec<PlaceholderCell>) {
        let Some(r) = self.rows.get(usize::from(row)) else {
            return;
        };
        let (Some(snapshot), true) = (
            self.snapshot,
            r.kind() == RowKind::Live && r.flags().kitty_placeholder(),
        ) else {
            return;
        };
        let mut buf = [0_u8; 4];
        for (col, cell) in r.cells().iter().enumerate() {
            let text = match cell.cluster_index() {
                Some(i) => snapshot.cluster(i),
                None => match cell.scalar() {
                    Some(ch) => ch.encode_utf8(&mut buf),
                    None => continue,
                },
            };
            let Ok(col) = u16::try_from(col) else { break };
            if let Some(c) = placeholder_cell(col, text, &snapshot.style(cell.style())) {
                out.push(c);
            }
        }
    }
}

impl Frame {
    /// Resolves the Kitty placements of `graphics` into `self.kitty`, once, last in
    /// `begin`. A changed list bumps the frame generation and marks the report changed.
    pub(super) fn capture_graphics(
        &mut self,
        graphics: Option<&mut GraphicsState>,
        now_ms: u64,
        locator: Option<&mut dyn ViewLocator>,
    ) {
        let Some(graphics) = graphics else { return };
        graphics.set_now_ms(now_ms);
        let Frame {
            rows,
            keys,
            snapshot,
            kitty,
            layout_gen,
            live_epoch,
            cell_px,
            cols,
            generation,
            report,
            ..
        } = self;
        let mut own;
        let view: &mut dyn ViewLocator = match locator {
            Some(v) => v,
            None => {
                let mut epoch = mix(*layout_gen, *live_epoch);
                for k in keys.iter() {
                    epoch = mix(epoch, mix(k.line.get(), u64::from(k.start)));
                }
                for r in rows.iter().filter(|r| r.flags().kitty_placeholder()) {
                    epoch = mix(epoch, r.stamp);
                }
                own = FrameRows {
                    rows: rows.as_slice(),
                    snapshot: snapshot.as_deref(),
                    cell: *cell_px,
                    cols: u16::try_from(*cols).unwrap_or(u16::MAX),
                    epoch,
                };
                &mut own
            }
        };
        // A view that is not ready still changes the pending flag, so a new generation of the
        // list counts as a change whichever way `resolve` answered.
        let before = kitty.generation;
        let rebuilt = graphics.resolve(view, kitty).unwrap_or(false);
        if rebuilt || kitty.generation != before {
            *generation = generation.saturating_add(1);
            report.changed = true;
        }
    }
}
