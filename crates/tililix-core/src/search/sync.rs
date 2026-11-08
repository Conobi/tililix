//! How the copy follows the terminal. `plan` decides, from what a turn
//! sees under the lock, whether the copy restarts or reads the rows that
//! changed; `Mirror` runs a turn through a [`Source`], which the worker
//! implements over the locked terminal and the tests over a model terminal.

use std::ops::Range;
use std::time::Duration;

use tililix_vt::reader::{AnchorAt, AnchorMark, RowText};
use tililix_vt::snapshot::ScreenKey;

use super::index::Index;
use super::matcher::Change;
use super::matches::Restart;
use super::schedule::{GAP_LIMIT, SLICE_CELLS, SLICE_START_ROWS, SLICE_TARGET};

/// What a turn reads from the terminal before planning.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Probe {
    pub screen: ScreenKey,
    pub cols: u16,
    pub rows: u16,
    pub scrollback_rows: u64,
    pub anchor: Option<AnchorAt>,
}

/// What a turn saw under the lock: the probe, the anchored row's text check
/// (true when the copy has no history row to compare) and how many unread
/// history rows the copy may catch up on ([`gap_rows`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Seen {
    pub probe: Probe,
    pub anchor_text_matches: bool,
    pub gap_rows: u64,
}

/// What a turn does with the copy.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Plan {
    /// Start a new epoch from the newest rows.
    Rebuild(Restart),
    /// `trimmed` rows were pruned; read history rows `new` and the screen
    /// rows `tail` (screen rows).
    Update {
        trimmed: u64,
        new: Range<u64>,
        tail: Range<u64>,
    },
}

/// How long the last read slice of `rows` rows took.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SliceTiming {
    pub rows: u64,
    pub took: Duration,
}

/// Rebuild when there is no copy (`Open`), the grid changed (`Grid`), the
/// anchor is gone, from another epoch, on other text or inconsistent
/// (`Lost`), or more than `seen.gap_rows` rows of new history wait
/// (`Behind`). Otherwise the new base is `abs − y`, which keeps every row
/// number: `trimmed = new base − old base`.
pub fn plan(index: Option<&Index>, seen: &Seen) -> Plan {
    let Some(index) = index else {
        return Plan::Rebuild(Restart::Open);
    };
    let p = &seen.probe;
    if index.grid() != (p.cols, p.rows) {
        return Plan::Rebuild(Restart::Grid);
    }
    let Some(at) = p
        .anchor
        .filter(|at| at.mark.epoch == index.epoch() && seen.anchor_text_matches)
    else {
        return Plan::Rebuild(Restart::Lost);
    };
    let Some(base) = at.mark.abs.checked_sub(at.y).filter(|&b| b >= index.base()) else {
        return Plan::Rebuild(Restart::Lost);
    };
    let Some(from) = index
        .history_rows()
        .end
        .checked_sub(base)
        .filter(|&y| y <= p.scrollback_rows)
    else {
        return Plan::Rebuild(Restart::Lost);
    };
    if p.scrollback_rows - from > seen.gap_rows {
        return Plan::Rebuild(Restart::Behind);
    }
    let sb = p.scrollback_rows;
    Plan::Update {
        trimmed: base - index.base(),
        new: from..sb,
        tail: sb..sb + u64::from(p.rows),
    }
}

/// The next older slice to fill, in screen rows, or `None` once the copy
/// reaches screen row 0.
pub fn fill_slice(index: &Index, slice_rows: u64) -> Option<Range<u64>> {
    let end = index.history_rows().start.checked_sub(index.base())?;
    (end > 0).then(|| end.saturating_sub(slice_rows.max(1))..end)
}

/// Rows for the next read slice. The first is [`SLICE_START_ROWS`]; each
/// later one is sized from the last slice's cost per row to take about
/// [`SLICE_TARGET`], growing at most twofold per slice, between one row and
/// [`SLICE_CELLS`] / cols. Called before every slice, so a turn that meets
/// slow rows (wide graphemes, costly wrap reads) shrinks its next slice at
/// once instead of overrunning its budget for several turns.
pub fn slice_rows(cols: u16, last: Option<SliceTiming>) -> u64 {
    slice_rows_of(SLICE_CELLS, cols, last)
}

/// [`slice_rows`] for a budget of `cells` (models use small slices).
pub fn slice_rows_of(cells: u64, cols: u16, last: Option<SliceTiming>) -> u64 {
    let most = (cells / u64::from(cols.max(1))).max(1);
    let Some(t) = last else {
        return SLICE_START_ROWS.min(most);
    };
    let per_row = t.took.as_nanos() / u128::from(t.rows.max(1));
    let fit = SLICE_TARGET
        .as_nanos()
        .checked_div(per_row)
        .map_or(u64::MAX, |n| u64::try_from(n).unwrap_or(u64::MAX));
    fit.min(t.rows.saturating_mul(2)).clamp(1, most)
}

/// Unread history rows a copy of `cells`-cell slices may still catch up on:
/// [`GAP_LIMIT`] full slices, in rows of `cols` cells. Fixed per grid, so
/// slices shrunk by slow reads never make a burst of wide-line output
/// restart the copy.
pub fn gap_rows(cells: u64, cols: u16) -> u64 {
    GAP_LIMIT.saturating_mul((cells / u64::from(cols.max(1))).max(1))
}

/// What a turn reads from and writes to. The worker implements it over the
/// locked terminal; models implement it for tests.
pub trait Source {
    /// The terminal's state at the start of a turn.
    fn probe(&mut self) -> Probe;
    /// Reads screen rows `rows` of the active screen; how long it took, or
    /// `None` when the rows could not be read.
    fn read(&mut self, rows: Range<u64>, out: &mut RowText) -> Option<Duration>;
    /// Tracks screen row `y` of the active screen as `mark`.
    fn set_anchor(&mut self, y: u64, mark: AnchorMark);
    /// Asked after each slice: false once the turn must end (someone waits
    /// for the lock, or the budget is spent).
    fn keep_going(&mut self) -> bool;
}

/// What one turn did, for matching and scheduling.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Turn {
    pub screen: ScreenKey,
    pub restart: Option<Restart>,
    pub change: Change,
    pub rows_read: u64,
    /// Older history is still unread.
    pub fill_pending: bool,
    /// The turn ended before the new rows and the screen rows were read.
    pub cut_short: bool,
    /// A read failed: retrying at once would fail again, so the caller
    /// waits before the next turn.
    pub read_failed: bool,
}

/// The copies of a pane: the primary screen's (kept frozen while the
/// alternate screen shows) and the alternate screen's (its screen rows
/// only, numbered from 0, no anchor).
#[derive(Debug, Clone)]
pub struct Mirror {
    primary: Option<Index>,
    alt: Option<Index>,
    slice_cells: u64,
    last_slice: Option<SliceTiming>,
    buf: RowText,
    /// A read of the current turn failed.
    read_failed: bool,
}

impl Mirror {
    /// No copy yet; slices of `slice_cells` cells ([`SLICE_CELLS`] in the worker).
    pub fn new(slice_cells: u64) -> Self {
        Self {
            primary: None,
            alt: None,
            slice_cells,
            last_slice: None,
            buf: RowText::new(),
            read_failed: false,
        }
    }

    /// The copy of `screen`, once a turn has read it.
    pub fn index(&self, screen: ScreenKey) -> Option<&Index> {
        match screen {
            ScreenKey::Primary => self.primary.as_ref(),
            ScreenKey::Alternate => self.alt.as_ref(),
        }
    }

    /// One lock turn: probe, plan, then read slices newest first (new
    /// history rows, the screen rows, then fill slices until the copy
    /// reaches the oldest row), asking `keep_going` after each slice and
    /// sizing each slice from the last one's cost; the anchor moves to the
    /// newest history row read. `epochs` hands out process-unique epochs for
    /// new copies. The fill goes on while the match set is capped too: the
    /// copy serves the next query, which may not cap.
    pub fn turn(&mut self, src: &mut dyn Source, epochs: &mut dyn FnMut() -> u32) -> Turn {
        self.read_failed = false;
        let probe = src.probe();
        match probe.screen {
            ScreenKey::Alternate => self.alt_turn(src, probe, epochs),
            ScreenKey::Primary => {
                self.alt = None;
                self.primary_turn(src, probe, epochs)
            }
        }
    }

    /// Reads `rows` into the buffer and counts them; how long it took.
    fn read(&mut self, src: &mut dyn Source, rows: Range<u64>, read: &mut u64) -> Option<Duration> {
        let n = rows.end - rows.start;
        let Some(took) = src.read(rows, &mut self.buf) else {
            self.read_failed = true;
            return None;
        };
        *read += n;
        Some(took)
    }

    /// Reads one history slice and keeps its cost for the next slice's size.
    /// Only history slices are timed: the one-row anchor check and the screen
    /// rows would make the next slice tiny.
    fn read_slice(&mut self, src: &mut dyn Source, rows: Range<u64>, read: &mut u64) -> bool {
        let n = rows.end - rows.start;
        match self.read(src, rows, read) {
            Some(took) => {
                self.last_slice = Some(SliceTiming { rows: n, took });
                true
            }
            None => false,
        }
    }

    /// Rows for the next history slice on a grid of `cols` columns.
    fn next_slice(&self, cols: u16) -> u64 {
        slice_rows_of(self.slice_cells, cols, self.last_slice)
    }

    fn alt_turn(
        &mut self,
        src: &mut dyn Source,
        probe: Probe,
        epochs: &mut dyn FnMut() -> u32,
    ) -> Turn {
        let restart = match &self.alt {
            Some(i) if i.grid() == (probe.cols, probe.rows) => None,
            Some(_) => Some(Restart::Grid),
            None => Some(Restart::Open),
        };
        if restart.is_some() {
            self.alt = Some(Index::new(epochs(), probe.cols, probe.rows));
        }
        let rows = probe.scrollback_rows..probe.scrollback_rows + u64::from(probe.rows);
        let mut read = 0;
        let tail = self.read(src, rows.clone(), &mut read).is_some();
        let alt = self.alt.as_mut().expect("set above");
        if tail {
            alt.set_tail(rows.start, &self.buf);
        }
        Turn {
            screen: ScreenKey::Alternate,
            restart,
            change: Change {
                first_live: alt.history_rows().start,
                tail,
                ..Change::default()
            },
            rows_read: read,
            fill_pending: false,
            cut_short: !tail,
            read_failed: self.read_failed,
        }
    }

    /// Whether the anchored row still holds the copy's newest history row
    /// (a guard: libghostty 1.0 drops a ref on an erased row, but a ref left at
    /// the top on other text must not keep the copy); true when there is nothing to compare.
    fn anchor_text_matches(&mut self, src: &mut dyn Source, probe: &Probe, read: &mut u64) -> bool {
        let (Some(at), Some(index)) = (probe.anchor, self.primary.as_ref()) else {
            return true;
        };
        let Some((row, text)) = index.newest_history_row() else {
            return true;
        };
        if at.mark.epoch != index.epoch() || at.mark.abs != row {
            return true;
        }
        let text = text.to_vec();
        if self.read(src, at.y..at.y + 1, read).is_none() {
            return false;
        }
        let mut now = self.buf.row(0).to_vec();
        now.make_ascii_lowercase();
        now == text
    }

    fn primary_turn(
        &mut self,
        src: &mut dyn Source,
        probe: Probe,
        epochs: &mut dyn FnMut() -> u32,
    ) -> Turn {
        let mut read = 0;
        let anchor_text_matches = self.anchor_text_matches(src, &probe, &mut read);
        let seen = Seen {
            probe,
            anchor_text_matches,
            gap_rows: gap_rows(self.slice_cells, probe.cols),
        };
        let sb = probe.scrollback_rows;
        let tail_rows = sb..sb + u64::from(probe.rows);
        let plan = plan(self.primary.as_ref(), &seen);
        let restart = match &plan {
            Plan::Rebuild(r) => Some(*r),
            Plan::Update { .. } => None,
        };
        let mut change = Change::default();
        // Every row due before the screen rows was read in this turn.
        let mut done = true;
        match plan {
            Plan::Rebuild(_) => {
                let epoch = epochs();
                self.primary = Some(Index::new(epoch, probe.cols, probe.rows));
                // Base 0: abs = screen row. The newest history row, or the
                // screen's first row when there is no history yet.
                let y = sb.saturating_sub(1);
                src.set_anchor(y, AnchorMark { abs: y, epoch });
            }
            Plan::Update { trimmed, new, .. } => {
                let index = self
                    .primary
                    .as_mut()
                    .expect("plan updates only an open copy");
                let base = index.base() + trimmed;
                index.set_base(base);
                index.trim_front(base);
                let epoch = index.epoch();
                change.first_live = base;
                let mut y = new.start;
                while y < new.end {
                    let end = (y + self.next_slice(probe.cols)).min(new.end);
                    if !self.read_slice(src, y..end, &mut read) {
                        done = false;
                        break;
                    }
                    self.primary
                        .as_mut()
                        .expect("open")
                        .append_history(base + y, &self.buf);
                    src.set_anchor(
                        end - 1,
                        AnchorMark {
                            abs: base + end - 1,
                            epoch,
                        },
                    );
                    y = end;
                    if !src.keep_going() {
                        done = false;
                        break;
                    }
                }
                change.appended = base + new.start..base + y;
            }
        }
        if done {
            if self.read(src, tail_rows.clone(), &mut read).is_some() {
                let index = self.primary.as_mut().expect("open");
                let base = index.base();
                index.set_tail(base + tail_rows.start, &self.buf);
                change.tail = true;
            } else {
                done = false;
            }
        }
        let start = self.primary.as_ref().map_or(0, |i| i.history_rows().start);
        if done {
            // A new copy reads its newest slice without asking, so its first
            // post already has matches.
            let mut ask = restart.is_none();
            while let Some(rows) = self
                .primary
                .as_ref()
                .and_then(|i| fill_slice(i, self.next_slice(probe.cols)))
            {
                if ask && !src.keep_going() {
                    break;
                }
                ask = true;
                if !self.read_slice(src, rows.clone(), &mut read) {
                    break;
                }
                let index = self.primary.as_mut().expect("open");
                let base = index.base();
                index.prepend_history(base + rows.start, &self.buf);
            }
        }
        let index = self.primary.as_ref().expect("a primary turn leaves a copy");
        change.prepended = index.history_rows().start..start;
        Turn {
            screen: ScreenKey::Primary,
            restart,
            change,
            rows_read: read,
            fill_pending: fill_slice(index, 1).is_some(),
            cut_short: !done,
            read_failed: self.read_failed,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::search::index::tests::text;
    use tililix_vt::reader::{AnchorAt, AnchorMark};
    use tililix_vt::snapshot::ScreenKey;

    /// A copy of epoch 3 on 10×4 with history rows 100..110 and its tail.
    fn copy() -> Index {
        let mut index = Index::new(3, 10, 4);
        index.set_base(100);
        let rows: Vec<(&str, bool)> = vec![("h", false); 10];
        index.set_tail(110, &text(&[]));
        index.append_history(100, &text(&rows));
        index.set_tail(110, &text(&[("s", false); 4]));
        index
    }

    fn seen(sb: u64, anchor: Option<(u64, u64, u32)>, text_ok: bool) -> Seen {
        Seen {
            probe: Probe {
                screen: ScreenKey::Primary,
                cols: 10,
                rows: 4,
                scrollback_rows: sb,
                anchor: anchor.map(|(y, abs, epoch)| AnchorAt {
                    y,
                    mark: AnchorMark { abs, epoch },
                }),
            },
            anchor_text_matches: text_ok,
            gap_rows: 20,
        }
    }

    #[test]
    fn a_moved_anchor_trims_old_y_minus_new_y_rows() {
        // The newest history row (abs 109) was at y 9; 3 rows were pruned and
        // 6 new history rows arrived: now y 6 of 13.
        assert_eq!(
            plan(Some(&copy()), &seen(13, Some((6, 109, 3)), true)),
            Plan::Update {
                trimmed: 3,
                new: 7..13,
                tail: 13..17
            }
        );
    }

    #[test]
    fn a_lost_anchor_rebuilds() {
        assert_eq!(
            plan(Some(&copy()), &seen(13, None, true)),
            Plan::Rebuild(Restart::Lost)
        );
        assert_eq!(
            plan(Some(&copy()), &seen(13, Some((6, 109, 4)), true)),
            Plan::Rebuild(Restart::Lost),
            "another epoch"
        );
        assert_eq!(
            plan(None, &seen(13, None, true)),
            Plan::Rebuild(Restart::Open)
        );
    }

    #[test]
    fn an_anchor_row_with_other_text_rebuilds() {
        // A ref left at y 0 with a value, on another row's text.
        assert_eq!(
            plan(Some(&copy()), &seen(0, Some((0, 109, 3)), false)),
            Plan::Rebuild(Restart::Lost)
        );
    }

    #[test]
    fn an_anchor_row_with_equal_text_keeps_the_copy() {
        assert_eq!(
            plan(Some(&copy()), &seen(10, Some((9, 109, 3)), true)),
            Plan::Update {
                trimmed: 0,
                new: 10..10,
                tail: 10..14
            }
        );
        // Equal text at y 0 with an empty history would mean keeping one row past an
        // empty history: the new range runs backwards, so it rebuilds.
        assert_eq!(
            plan(Some(&copy()), &seen(0, Some((0, 109, 3)), true)),
            Plan::Rebuild(Restart::Lost)
        );
    }

    #[test]
    fn a_grid_size_change_rebuilds() {
        let mut s = seen(10, Some((9, 109, 3)), true);
        s.probe.cols = 11;
        assert_eq!(plan(Some(&copy()), &s), Plan::Rebuild(Restart::Grid));
        let mut s = seen(10, Some((9, 109, 3)), true);
        s.probe.rows = 5;
        assert_eq!(plan(Some(&copy()), &s), Plan::Rebuild(Restart::Grid));
    }

    #[test]
    fn a_gap_past_four_slices_restarts_from_the_newest() {
        assert!(
            matches!(
                plan(Some(&copy()), &seen(30, Some((9, 109, 3)), true)),
                Plan::Update { .. }
            ),
            "20 rows = the gap limit"
        );
        assert_eq!(
            plan(Some(&copy()), &seen(31, Some((9, 109, 3)), true)),
            Plan::Rebuild(Restart::Behind)
        );
        // The limit is four full slices of cells, whatever size the adaptive
        // slices have shrunk to.
        assert_eq!(gap_rows(SLICE_CELLS, 120), GAP_LIMIT * (SLICE_CELLS / 120));
        assert_eq!(
            gap_rows(SLICE_CELLS, 0),
            GAP_LIMIT * SLICE_CELLS,
            "a zero-width grid is one cell wide"
        );
    }

    #[test]
    fn fill_slices_walk_to_row_zero_and_stop() {
        let mut index = Index::new(1, 10, 4);
        index.set_tail(12, &text(&[]));
        assert_eq!(fill_slice(&index, 5), Some(7..12));
        index.prepend_history(7, &text(&[("x", false); 5]));
        assert_eq!(fill_slice(&index, 5), Some(2..7));
        index.prepend_history(2, &text(&[("x", false); 5]));
        assert_eq!(fill_slice(&index, 5), Some(0..2));
        index.prepend_history(0, &text(&[("x", false); 2]));
        assert_eq!(fill_slice(&index, 5), None);
    }

    #[test]
    fn slices_are_sized_by_cells_and_adapt_to_turn_time() {
        assert_eq!(
            slice_rows(120, None),
            SLICE_START_ROWS,
            "a pane's first slice is small"
        );
        assert_eq!(slice_rows_of(24, 8, None), 3, "never past the cell budget");
        assert_eq!(
            slice_rows(0, None),
            SLICE_START_ROWS,
            "a zero-width grid is one cell wide"
        );
        let most = SLICE_CELLS / 80;
        let after = |rows: u64, micros: u64| {
            Some(SliceTiming {
                rows,
                took: Duration::from_micros(micros),
            })
        };
        // 0.5 µs a row: 500 rows fit the 250 µs target.
        assert_eq!(
            slice_rows(80, after(100, 50)),
            200,
            "grows at most twofold per slice"
        );
        assert_eq!(
            slice_rows(80, after(400, 200)),
            500,
            "sized to the target from the cost per row"
        );
        // 10 µs a row (wide graphemes, slow wrap reads): shrinks at once, not by halves.
        assert_eq!(slice_rows(80, after(800, 8000)), 25);
        assert_eq!(
            slice_rows(80, after(most, 0)),
            most,
            "never past the cell budget"
        );
        assert_eq!(slice_rows(80, after(1, 5000)), 1, "never below one row");
    }

    use crate::search::index::AbsRow;
    use crate::search::matcher::{scan_all, scan_update, Needle};
    use crate::search::matches::MatchSet;
    use proptest::prelude::*;

    /// A model terminal: primary history + screen, an optional alternate
    /// screen, page pruning, ED3, RIS, resize, and the tracked row's
    /// libghostty semantics as the reader canaries pin them. Reads cost
    /// `row_cost` a row and are recorded in `reads`.
    #[derive(Debug, Clone)]
    struct Model {
        cols: u16,
        rows: usize,
        history: Vec<(Vec<u8>, bool)>,
        screen: Vec<(Vec<u8>, bool)>,
        alt: Option<Vec<(Vec<u8>, bool)>>,
        max_history: usize,
        page: usize,
        anchor: Option<(u64, AnchorMark, bool)>,
        next: u64,
        reads_left: usize,
        row_cost: Duration,
        reads: Vec<Range<u64>>,
        fail_reads: bool,
    }

    #[derive(Debug, Clone)]
    enum Event {
        Lines(usize),
        Ed3,
        Ris { keeps_anchor: bool },
        Resize,
        AltEnter,
        AltExit,
        Turn { reads: usize },
    }

    impl Model {
        fn new(cols: u16, rows: usize, max_history: usize, page: usize) -> Self {
            Self {
                cols,
                rows,
                history: vec![],
                screen: vec![(vec![], false); rows],
                alt: None,
                max_history,
                page,
                anchor: None,
                next: 0,
                reads_left: 0,
                row_cost: Duration::ZERO,
                reads: vec![],
                fail_reads: false,
            }
        }

        /// One output line: "L<n>" padded, wrapped over rows of `cols`.
        fn line(&mut self) -> Vec<(Vec<u8>, bool)> {
            let n = self.next;
            self.next += 1;
            let text = format!("L{n}{}", "x".repeat((n % 9) as usize)).into_bytes();
            let cols = usize::from(self.cols);
            let pieces: Vec<&[u8]> = text.chunks(cols).collect();
            pieces
                .iter()
                .enumerate()
                .map(|(i, p)| (p.to_vec(), i + 1 < pieces.len()))
                .collect()
        }

        fn output(&mut self, lines: usize) {
            for _ in 0..lines {
                for row in self.line() {
                    if let Some(alt) = self.alt.as_mut() {
                        alt.push(row);
                        alt.remove(0);
                        continue;
                    }
                    self.screen.push(row);
                    let top = self.screen.remove(0);
                    self.history.push(top);
                    while self.history.len() > self.max_history {
                        let page = self.page.min(self.history.len());
                        self.history.drain(..page);
                        if let Some((y, _, live)) = self.anchor.as_mut() {
                            if *y < page as u64 {
                                *live = false
                            } else {
                                *y -= page as u64
                            }
                        }
                    }
                }
            }
        }

        fn apply(&mut self, event: &Event, mirror: &mut Mirror, epochs: &mut u32) {
            match *event {
                Event::Lines(n) => self.output(n),
                Event::Ed3 if self.alt.is_none() => {
                    // Upstream marks pins on erased history rows as garbage: the
                    // ref loses its value; one on a screen row only moves up.
                    let n = self.history.len() as u64;
                    self.history.clear();
                    if let Some((y, _, live)) = self.anchor.as_mut() {
                        if *y < n {
                            *live = false
                        } else {
                            *y -= n
                        }
                    }
                }
                Event::Ed3 => {}
                Event::Ris { keeps_anchor } => {
                    self.history.clear();
                    self.screen = vec![(vec![], false); self.rows];
                    self.alt = None;
                    if let Some((y, _, live)) = self.anchor.as_mut() {
                        *y = 0;
                        *live = keeps_anchor;
                    }
                }
                Event::Resize => {
                    self.cols = if self.cols > 4 {
                        self.cols - 1
                    } else {
                        self.cols + 3
                    }
                }
                Event::AltEnter => self.alt = Some(vec![(vec![], false); self.rows]),
                Event::AltExit => self.alt = None,
                Event::Turn { reads } => {
                    self.reads_left = reads;
                    let mut next = || {
                        *epochs += 1;
                        *epochs
                    };
                    let _ = mirror.turn(self, &mut next);
                }
            }
        }

        fn active(&self) -> Vec<(Vec<u8>, bool)> {
            match &self.alt {
                Some(alt) => alt.clone(),
                None => self
                    .history
                    .iter()
                    .chain(self.screen.iter())
                    .cloned()
                    .collect(),
            }
        }
    }

    impl Source for Model {
        fn probe(&mut self) -> Probe {
            Probe {
                screen: if self.alt.is_some() {
                    ScreenKey::Alternate
                } else {
                    ScreenKey::Primary
                },
                cols: self.cols,
                rows: self.rows as u16,
                scrollback_rows: if self.alt.is_some() {
                    0
                } else {
                    self.history.len() as u64
                },
                anchor: self
                    .anchor
                    .filter(|a| a.2)
                    .map(|(y, mark, _)| AnchorAt { y, mark }),
            }
        }

        fn read(&mut self, rows: Range<u64>, out: &mut RowText) -> Option<Duration> {
            if self.fail_reads {
                return None;
            }
            let all = self.active();
            let picked = all.get(rows.start as usize..rows.end as usize)?;
            *out = RowText::from_rows(picked.iter().map(|(t, w)| (t.as_slice(), *w)));
            self.reads.push(rows.clone());
            Some(self.row_cost * (rows.end - rows.start) as u32)
        }

        fn set_anchor(&mut self, y: u64, mark: AnchorMark) {
            assert!(
                self.alt.is_none(),
                "the anchor is never set on the alternate screen"
            );
            self.anchor = Some((y, mark, true));
        }

        fn keep_going(&mut self) -> bool {
            self.reads_left = self.reads_left.saturating_sub(1);
            self.reads_left > 0
        }
    }

    /// Turns with no budget limit until nothing is pending.
    fn settle(model: &mut Model, mirror: &mut Mirror, epochs: &mut u32) {
        for _ in 0..1000 {
            model.reads_left = usize::MAX;
            let mut next = || {
                *epochs += 1;
                *epochs
            };
            let turn = mirror.turn(model, &mut next);
            if !turn.fill_pending && !turn.cut_short {
                return;
            }
        }
        panic!("the copy never settled");
    }

    fn event() -> impl Strategy<Value = Event> {
        prop_oneof![
            6 => (1usize..30).prop_map(Event::Lines),
            6 => (0usize..4).prop_map(|reads| Event::Turn { reads }),
            1 => Just(Event::Ed3),
            1 => any::<bool>().prop_map(|keeps_anchor| Event::Ris { keeps_anchor }),
            1 => Just(Event::Resize),
            1 => Just(Event::AltEnter),
            1 => Just(Event::AltExit),
        ]
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(256))]

        #[test]
        fn plans_keep_the_copy_equal_to_a_fresh_read(
            cols in 4u16..12, rows in 2usize..6, max_history in 10usize..40, page in 3usize..9,
            events in proptest::collection::vec(event(), 1..40),
        ) {
            let mut model = Model::new(cols, rows, max_history, page);
            // At most three rows per slice and a gap of twelve rows: a burst
            // of lines falls behind.
            let mut mirror = Mirror::new(u64::from(cols) * 3);
            let mut epochs = 0;
            for e in &events {
                model.apply(e, &mut mirror, &mut epochs);
            }
            settle(&mut model, &mut mirror, &mut epochs);
            let screen = if model.alt.is_some() { ScreenKey::Alternate } else { ScreenKey::Primary };
            let index = mirror.index(screen).expect("a settled copy");
            let want: Vec<(u64, Vec<u8>, bool)> = model.active().into_iter().enumerate()
                .map(|(y, (t, w))| (index.base() + y as u64, t.to_ascii_lowercase(), w)).collect();
            let got: Vec<(AbsRow, Vec<u8>, bool)> = index.rows().map(|r| (r.row, r.text.to_vec(), r.wrapped)).collect();
            prop_assert_eq!(got, want);
        }

        /// The worker's matching, turn by turn: a set reset on a restart (or
        /// a new epoch) and then `scan_update` with the turn's `Change`,
        /// which combines fill, appended and screen rows, must equal a full
        /// rescan of the copy after every turn.
        #[test]
        fn incremental_matching_follows_every_turn(
            cols in 4u16..12, rows in 2usize..6, max_history in 10usize..40, page in 3usize..9,
            events in proptest::collection::vec(event(), 1..40),
            n in "[lx0-9]{1,3}",
        ) {
            let needle = Needle::new(&n).expect("a needle");
            let mut model = Model::new(cols, rows, max_history, page);
            let mut mirror = Mirror::new(u64::from(cols) * 3);
            let mut epochs = 0;
            let (mut primary, mut alt) = (MatchSet::new(0), MatchSet::new(0));
            for e in &events {
                let Event::Turn { reads } = *e else {
                    model.apply(e, &mut mirror, &mut epochs);
                    continue;
                };
                model.reads_left = reads;
                let mut next = || { epochs += 1; epochs };
                let turn = mirror.turn(&mut model, &mut next);
                let Some(index) = mirror.index(turn.screen) else {
                    continue;
                };
                let set = match turn.screen {
                    ScreenKey::Primary => &mut primary,
                    ScreenKey::Alternate => &mut alt,
                };
                // As the worker's `Run::apply` does.
                if turn.restart.is_some() || set.epoch() != index.epoch() {
                    *set = MatchSet::new(index.epoch());
                }
                scan_update(index, &needle, usize::MAX, &turn.change, set);
                let mut full = MatchSet::new(index.epoch());
                let _ = scan_all(index, &needle, usize::MAX, &mut |_| true, &mut full);
                prop_assert_eq!(set.iter().copied().collect::<Vec<_>>(), full.iter().copied().collect::<Vec<_>>(), "after {:?}", turn.change);
            }
        }
    }

    #[test]
    fn a_turn_reports_a_failed_read() {
        let mut model = Model::new(8, 3, 100, 10);
        model.output(20);
        let mut mirror = Mirror::new(8 * 3);
        let mut epochs = 0;
        model.reads_left = usize::MAX;
        let mut next = || {
            epochs += 1;
            epochs
        };
        assert!(!mirror.turn(&mut model, &mut next).read_failed);
        model.fail_reads = true;
        model.output(1);
        assert!(
            mirror.turn(&mut model, &mut next).read_failed,
            "the new rows could not be read"
        );
        model.apply(&Event::AltEnter, &mut mirror, &mut 0);
        assert!(
            mirror.turn(&mut model, &mut next).read_failed,
            "the alternate screen could not be read"
        );
    }

    #[test]
    fn slices_adapt_within_a_turn() {
        // 8 columns, slices of at most 1000 rows; four slices in one rebuild
        // turn (the first is read without asking, then three keep_going).
        for (cost_ns, want) in [
            (10_000u64, vec![32, 25, 25, 25]),
            (100, vec![32, 64, 128, 256]),
        ] {
            let mut model = Model::new(8, 3, 100_000, 10);
            model.output(1000);
            model.row_cost = Duration::from_nanos(cost_ns);
            model.reads_left = 4;
            let mut mirror = Mirror::new(8 * 1000);
            let mut epochs = 0;
            let mut next = || {
                epochs += 1;
                epochs
            };
            let _ = mirror.turn(&mut model, &mut next);
            let history = model.history.len() as u64;
            let slices: Vec<u64> = model
                .reads
                .iter()
                .filter(|r| r.end <= history)
                .map(|r| r.end - r.start)
                .collect();
            assert_eq!(slices, want, "{cost_ns} ns a row");
        }
    }

    #[test]
    fn the_alternate_screen_keeps_the_primary_copy_frozen() {
        let mut model = Model::new(8, 3, 100, 10);
        let mut mirror = Mirror::new(8 * 3);
        let mut epochs = 0;
        model.output(20);
        settle(&mut model, &mut mirror, &mut epochs);
        let primary = mirror
            .index(ScreenKey::Primary)
            .cloned()
            .expect("primary copy");
        model.apply(&Event::AltEnter, &mut mirror, &mut epochs);
        model.output(10);
        settle(&mut model, &mut mirror, &mut epochs);
        assert_eq!(
            mirror.index(ScreenKey::Primary),
            Some(&primary),
            "frozen while the alternate screen shows"
        );
        let alt = mirror.index(ScreenKey::Alternate).expect("its own copy");
        assert_eq!(
            (alt.base(), alt.history_rows()),
            (0, 0..0),
            "base 0, no history, no anchor"
        );
        model.apply(&Event::AltExit, &mut mirror, &mut epochs);
        let mut next = || {
            epochs += 1;
            epochs
        };
        model.reads_left = usize::MAX;
        let turn = mirror.turn(&mut model, &mut next);
        assert_eq!(turn.restart, None, "the primary anchor still holds");
        assert_eq!(turn.screen, ScreenKey::Primary);
    }
}
