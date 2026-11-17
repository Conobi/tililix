//! The search's progress as a bounded state machine: what the spinner beside
//! the counter says. Pure; the caller feeds it counts and reads the state.
//!
//! The percentage measures the backlog that existed when a search (an *epoch*)
//! started, so lines that arrive later never count: the caller reports as
//! `scanned` only lines of that backlog (and of a gap opened since) and
//! scans newer lines without telling the tracker. Lines that can never be
//! scanned (given up, below the floor) leave the denominator, so the state
//! always ends in [`Progress::Complete`] or [`Progress::CannotComplete`].

use std::time::Duration;

/// A building search shows its spinner only after this long, so instant
/// answers never flash it.
pub const SPINNER_DELAY: Duration = Duration::from_millis(200);

/// Why a search can never cover the whole history; the counter shows "+".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Why {
    /// The memory ceiling stopped the fill: older lines are not kept.
    CeilingStopped,
    /// A chunk failed to decode twice and was given up.
    ChunkGivenUp,
    /// A line passed the per-line byte cap: the copy keeps its start only.
    LineCut,
    /// The maintainer panicked twice; search is off for the pane.
    MaintainerDisabled,
}

/// Where a search stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Progress {
    /// A backlog remains: `scanned` of `backlog` lines are done.
    Building { scanned: u64, backlog: u64 },
    /// Everything was scanned and no gap is open.
    Complete,
    /// The search will not cover everything.
    CannotComplete(Why),
}

/// Counts for one pane's search. A new needle, a clear, or an edit that
/// re-reads a chunk starts a new epoch with [`Tracker::new_epoch`].
#[derive(Debug, Default)]
pub struct Tracker {
    epoch: u32,
    backlog: u64,
    scanned: u64,
    given_up: u64,
    below_floor: u64,
    gap_open: bool,
    /// Line ids below this are already in the backlog or the gap: a gap that
    /// grows adds only the lines above it.
    counted_to: u64,
    ceiling_stopped: bool,
    chunk_given_up: bool,
    line_cut: bool,
    disabled: bool,
}

impl Tracker {
    /// Starts a new epoch over `backlog_lines` (a gap already open at the
    /// start is added with [`Tracker::gap_open`]). Everything but the
    /// disabled state is reset: the caller reports again the lines that are
    /// still given up or below the floor.
    pub fn new_epoch(&mut self, backlog_lines: u64) {
        *self = Tracker {
            epoch: self.epoch.wrapping_add(1),
            backlog: backlog_lines,
            disabled: self.disabled,
            ..Tracker::default()
        };
    }

    /// The epoch's number; changes at every [`Tracker::new_epoch`].
    pub fn epoch(&self) -> u32 {
        self.epoch
    }

    /// `lines` more of the backlog were scanned. Over-reporting is clamped.
    pub fn scanned(&mut self, lines: u64) {
        self.scanned = self.scanned.saturating_add(lines);
    }

    /// `lines` of the backlog were given up: they leave the denominator and
    /// the search cannot complete.
    pub fn given_up(&mut self, lines: u64) {
        self.given_up = self.given_up.saturating_add(lines);
        self.chunk_given_up |= lines > 0;
    }

    /// A line was cut at the byte cap: its rest is not searchable.
    pub fn line_cut(&mut self) {
        self.line_cut = true;
    }

    /// `lines` of the backlog lie below the floor (the ceiling stopped the
    /// fill): they leave the denominator and the search cannot complete.
    pub fn below_floor(&mut self, lines: u64) {
        self.below_floor = self.below_floor.saturating_add(lines);
        self.ceiling_stopped |= lines > 0;
    }

    /// Lines `start..end` are missing from the copy (a gap opened, or an open
    /// one grew past a newer flood): the ones not counted yet join the
    /// backlog, and the search cannot complete until [`Tracker::gap_closed`].
    /// A grown gap still holds its old lines, so they are not counted twice.
    pub fn gap_open(&mut self, start: u64, end: u64) {
        let lines = end.saturating_sub(start.max(self.counted_to));
        self.counted_to = self.counted_to.max(end);
        self.backlog = self.backlog.saturating_add(lines);
        self.gap_open = true;
    }

    /// The gap is filled; its lines still have to be scanned.
    pub fn gap_closed(&mut self) {
        self.gap_open = false;
    }

    /// Search is off for this pane for good (the maintainer panicked twice).
    pub fn disable(&mut self) {
        self.disabled = true;
    }

    /// Lines of the denominator not scanned yet.
    pub fn remaining(&self) -> u64 {
        let total = self.denominator();
        total - self.scanned.min(total)
    }

    /// The state to show. `Building` never reports more scanned than the
    /// backlog; the cannot-complete reasons rank disabled, given-up, line cut, ceiling.
    pub fn state(&self) -> Progress {
        if self.disabled {
            return Progress::CannotComplete(Why::MaintainerDisabled);
        }
        if self.chunk_given_up {
            return Progress::CannotComplete(Why::ChunkGivenUp);
        }
        if self.line_cut {
            return Progress::CannotComplete(Why::LineCut);
        }
        if self.ceiling_stopped {
            return Progress::CannotComplete(Why::CeilingStopped);
        }
        if self.remaining() == 0 && !self.gap_open {
            return Progress::Complete;
        }
        let backlog = self.denominator();
        Progress::Building {
            scanned: self.scanned.min(backlog),
            backlog,
        }
    }

    fn denominator(&self) -> u64 {
        self.backlog
            .saturating_sub(self.given_up)
            .saturating_sub(self.below_floor)
    }
}

impl Progress {
    /// Whole percent of the backlog scanned while building, rounded down so
    /// 100 means done; `None` when no share is meaningful (nothing counted,
    /// or every counted line scanned and a gap still open).
    pub fn percent(&self) -> Option<u32> {
        match *self {
            Progress::Building { scanned, backlog } if scanned < backlog => {
                Some((scanned * 100 / backlog) as u32)
            }
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests;
