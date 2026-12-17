//! OSC 8 hyperlinks on a frame: the link under a cell and the run of cells it covers.

mod uri;

pub use uri::{uri_flags, UriFlags};

use crate::readers::frame::{Frame, RowKind};
use crate::storage::{LinkRef, Wide};

/// Cells one span walk visits at most, in both directions together.
pub const WALK_CAP: usize = 4096;

/// A run of linked cells; rows are frame rows, columns inclusive, in reading order.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct LinkSpan {
    /// First cell.
    pub first: (usize, usize),
    /// Last cell.
    pub last: (usize, usize),
    /// The walk stopped at [`WALK_CAP`] cells: the span is the part found.
    pub truncated: bool,
}

impl Frame {
    /// The cell a wide character's spacer belongs to: the lead cell itself, or the cell holding
    /// the character that wrapped to the next row for a spacer head.
    fn lead_cell(&self, row: usize, col: usize) -> Option<(usize, usize)> {
        let cell = self.rows.get(row)?.cells.get(col)?;
        match cell.wide() {
            Wide::SpacerTail => Some((row, col.checked_sub(1)?)),
            Wide::SpacerHead => Some((row.checked_add(1)?, 0)),
            _ => Some((row, col)),
        }
    }

    /// Whether two cells carry one link: the same explicit id and URI, or, with no id (each such
    /// link is its own), the same table id on rows of the same kind.
    fn same_link(&self, a: (usize, usize), b: (usize, usize)) -> bool {
        let (Some(la), Some(lb)) = (self.link_at(a.0, a.1), self.link_at(b.0, b.1)) else {
            return false;
        };
        if la != lb {
            return false;
        }
        la.id.is_some() || self.link_slot(a) == self.link_slot(b)
    }

    /// The kind of row and table id of the link under a cell (the lead cell of a wide one).
    fn link_slot(&self, at: (usize, usize)) -> Option<(RowKind, u32)> {
        let (row, col) = self.lead_cell(at.0, at.1)?;
        let frame_row = self.rows.get(row)?;
        let cell = frame_row.cells.get(col)?;
        Some((frame_row.kind, self.style(row, cell.style()).link.get()))
    }

    /// The link of the cell at (`row`, `col`), as stored: the URI is never edited or opened.
    /// `None` outside the frame, on text with no link, and on concealed (SGR 8) text.
    pub fn link_at(&self, row: usize, col: usize) -> Option<LinkRef<'_>> {
        let (row, col) = self.lead_cell(row, col)?;
        let frame_row = self.rows.get(row)?;
        let cell = frame_row.cells.get(col)?;
        let style = self.style(row, cell.style());
        if style.attrs.invisible() || style.link.get() == 0 {
            return None;
        }
        match frame_row.kind {
            RowKind::Live => self.snapshot.as_ref()?.link(style.link),
            RowKind::Frozen => self.view.locals.resolve_link(style.link),
            _ => None,
        }
    }

    /// The cell after (`forward`) or before (`!forward`) `at` in reading order; a row joins the
    /// next one only when it wraps.
    fn step(&self, at: (usize, usize), forward: bool) -> Option<(usize, usize)> {
        let (row, col) = at;
        if forward {
            let next = col.checked_add(1)?;
            if next < self.cols {
                return Some((row, next));
            }
            let next = row.checked_add(1)?;
            (self.rows.get(row)?.wraps() && next < self.rows.len()).then_some((next, 0))
        } else if let Some(left) = col.checked_sub(1) {
            Some((row, left))
        } else {
            let above = row.checked_sub(1)?;
            let last = self.cols.checked_sub(1)?;
            self.rows.get(above)?.wraps().then_some((above, last))
        }
    }

    /// The run of cells that carry the same link as the cell at (`row`, `col`), across wrapped
    /// rows, visiting at most [`WALK_CAP`] cells.
    pub fn link_span_at(&self, row: usize, col: usize) -> Option<LinkSpan> {
        self.link_at(row, col)?;
        let (mut first, mut last) = ((row, col), (row, col));
        let (mut back_done, mut fwd_done) = (false, false);
        let mut budget = WALK_CAP.saturating_sub(1);
        while budget > 0 && !(back_done && fwd_done) {
            for forward in [false, true] {
                let (done, end) = if forward {
                    (&mut fwd_done, &mut last)
                } else {
                    (&mut back_done, &mut first)
                };
                if *done || budget == 0 {
                    continue;
                }
                match self
                    .step(*end, forward)
                    .filter(|&next| self.same_link((row, col), next))
                {
                    Some(next) => {
                        *end = next;
                        budget = budget.saturating_sub(1);
                    }
                    None => *done = true,
                }
            }
        }
        Some(LinkSpan {
            first,
            last,
            truncated: !(back_done && fwd_done),
        })
    }
}
