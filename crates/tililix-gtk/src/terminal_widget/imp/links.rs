//! The link under the mouse pointer: an OSC 8 link, read from the live
//! terminal and followed across soft wraps, or else a URL found in the drawn
//! row's text; the pointer shape and the pane's link pill follow it.

use tililix_vt::snapshot::Snapshot;
use tililix_vt::{Cell, CellFlags, Screen, Terminal};

/// Cells one OSC 8 lookup visits at most, the pointer's included: the span
/// found by then is the link. Bounds the main thread's time under the lock.
pub(in crate::terminal_widget) const WALK_CAP: usize = 4096;

/// The URIs a lookup compares, kept between lookups so a walk allocates
/// nothing per cell.
#[derive(Debug, Default)]
pub(in crate::terminal_widget) struct LinkBuffers {
    /// The pointer cell's URI.
    target: Vec<u8>,
    /// The URI of the cell being compared.
    probe: Vec<u8>,
}

/// What the walk learns from one cell of the line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::terminal_widget) enum Probe {
    /// A wide character's second half (or the placeholder before one that
    /// wrapped): part of the link when the cell before it is.
    Spacer,
    /// Whether the cell carries the pointer cell's link.
    Link(bool),
}

/// An OSC 8 link found around a cell.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::terminal_widget) struct Osc8Link {
    /// `(viewport row, first col, end col exclusive)`, top to bottom.
    pub(in crate::terminal_widget) spans: Vec<(usize, usize, usize)>,
    /// Untrusted.
    pub(in crate::terminal_widget) url: String,
    /// First and last viewport rows of the soft-wrapped line walked.
    pub(in crate::terminal_widget) lines: (usize, usize),
}

/// Inclusive bounds, in cells of a line of `len` cells, of the link around
/// cell `hit` (which is linked). One cell backward and one forward in turn,
/// until both sides stop or `cap` cells were visited (`hit` counts as one),
/// so a capped link stays centred on the pointer. `probe` is called once per
/// visited cell, never for `hit`.
pub(in crate::terminal_widget) fn link_span(
    hit: usize,
    len: usize,
    cap: usize,
    mut probe: impl FnMut(usize) -> Probe,
) -> (usize, usize) {
    let (mut start, mut end) = (hit, hit);
    let mut budget = cap.saturating_sub(1);
    let mut back = hit.checked_sub(1);
    let mut forward = (hit + 1 < len).then_some(hit + 1);
    while budget > 0 && (back.is_some() || forward.is_some()) {
        if let Some(i) = back {
            budget -= 1;
            back = match probe(i) {
                Probe::Spacer => i.checked_sub(1),
                Probe::Link(true) => {
                    start = i;
                    i.checked_sub(1)
                }
                Probe::Link(false) => None,
            };
        }
        if budget == 0 {
            break;
        }
        if let Some(i) = forward {
            budget -= 1;
            forward = match probe(i) {
                Probe::Spacer | Probe::Link(true) => {
                    end = i;
                    (i + 1 < len).then_some(i + 1)
                }
                Probe::Link(false) => None,
            };
        }
    }
    (start, end)
}

/// Cells `start..=end` of a line that begins at viewport row `first`, as row
/// spans `(viewport row, first col, end col exclusive)`, top to bottom.
pub(in crate::terminal_widget) fn row_spans(
    first: usize,
    cols: usize,
    start: usize,
    end: usize,
) -> Vec<(usize, usize, usize)> {
    (start / cols..=end / cols)
        .map(|r| {
            let from = if r == start / cols { start % cols } else { 0 };
            let to = if r == end / cols {
                end % cols + 1
            } else {
                cols
            };
            (first + r, from, to)
        })
        .collect()
}

/// The column of the cell that owns viewport cell `(row, col)`: a wide
/// character's second half belongs to its first. The only place that
/// adjusts a pointer column.
pub(in crate::terminal_widget) fn lead_col(screen: &Screen, row: usize, col: usize) -> usize {
    if col > 0
        && screen
            .cell(row, col)
            .flags
            .contains(CellFlags::WIDE_CHAR_SPACER)
    {
        col - 1
    } else {
        col
    }
}

/// First and last viewport rows of the soft-wrapped line through `row`.
fn wrapped_line(screen: &Screen, row: usize) -> (usize, usize) {
    let mut first = row;
    while first > 0 && screen.is_row_wrapped(first - 1) {
        first -= 1;
    }
    let mut last = row;
    while last + 1 < screen.rows() && screen.is_row_wrapped(last) {
        last += 1;
    }
    (first, last)
}

/// A drawn cell that can be part of an OSC 8 link: flagged and not concealed.
fn linkable(cell: &Cell) -> bool {
    cell.flags.contains(CellFlags::HYPERLINK) && !cell.attrs.invisible
}

/// The OSC 8 link at viewport `(row, col)` of the drawn frame `snap`, its URIs
/// read from the live `terminal` (lock held): the run of cells with the
/// pointer cell's URI along its soft-wrapped line. `None` when the drawn cell
/// has no link, the live one has none, or a synchronized-output hold is
/// active (the drawn frame is not the live one).
pub(in crate::terminal_widget) fn osc8_link_at(
    snap: &Snapshot,
    terminal: &Terminal,
    row: usize,
    col: usize,
    bufs: &mut LinkBuffers,
) -> Option<Osc8Link> {
    let (screen, cols) = (snap.screen(), snap.cols());
    if row >= snap.rows() || col >= cols || terminal.hold_state().held() {
        return None;
    }
    let col = lead_col(screen, row, col);
    let LinkBuffers { target, probe } = bufs;
    if !linkable(screen.cell(row, col)) || !terminal.hyperlink_at(row, col, target) {
        return None;
    }
    let (first, last) = wrapped_line(screen, row);
    let at = |i: usize| (first + i / cols, i % cols);
    let hit = (row - first) * cols + col;
    let (start, end) = link_span(hit, (last - first + 1) * cols, WALK_CAP, |i| {
        let (r, c) = at(i);
        let cell = screen.cell(r, c);
        if cell.flags.contains(CellFlags::WIDE_CHAR_SPACER) {
            Probe::Spacer
        } else {
            Probe::Link(linkable(cell) && terminal.hyperlink_at(r, c, probe) && *probe == *target)
        }
    });
    Some(Osc8Link {
        spans: row_spans(first, cols, start, end),
        url: String::from_utf8(target.clone()).ok()?,
        lines: (first, last),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The walk over a line written as `L` (the pointer's link), `S` (a wide
    /// character's spacer) and `.` (anything else).
    fn walk(cells: &str, hit: usize) -> (usize, usize) {
        let cells: Vec<char> = cells.chars().collect();
        link_span(hit, cells.len(), WALK_CAP, |i| match cells[i] {
            'S' => Probe::Spacer,
            c => Probe::Link(c == 'L'),
        })
    }

    #[test]
    fn the_walk_stops_at_other_cells_and_keeps_wide_halves() {
        assert_eq!(walk("..LLL..", 3), (2, 4));
        assert_eq!(
            walk("LS.LSL", 3),
            (3, 5),
            "a wide link character keeps its second half"
        );
        assert_eq!(
            walk("LSL", 2),
            (0, 2),
            "backward over a spacer onto its first half"
        );
        assert_eq!(
            walk(".SLL", 2),
            (2, 3),
            "a spacer whose first half is not linked stays out"
        );
        assert_eq!(walk("LLLL", 0), (0, 3), "the line's edges");
    }

    /// Adversary: a link far longer than the cap is cut at the cap, around the
    /// pointer, and the pointer cell is not probed again.
    #[test]
    fn a_huge_link_stops_at_the_walk_cap() {
        let mut probed = 0;
        let (start, end) = link_span(5_000, 10_000, WALK_CAP, |_| {
            probed += 1;
            Probe::Link(true)
        });
        assert_eq!(end - start + 1, WALK_CAP);
        assert!(start < 5_000 && end > 5_000, "both sides of the pointer");
        assert_eq!(probed, WALK_CAP - 1);
        let (start, end) = link_span(0, 10_000, WALK_CAP, |_| Probe::Link(true));
        assert_eq!(
            (start, end),
            (0, WALK_CAP - 1),
            "the budget goes to the side that is left"
        );
    }

    #[test]
    fn a_span_becomes_one_range_per_row() {
        assert_eq!(row_spans(2, 10, 3, 6), [(2, 3, 7)]);
        assert_eq!(row_spans(2, 10, 7, 23), [(2, 7, 10), (3, 0, 10), (4, 0, 4)]);
    }

    fn osc8(uri: &str, text: &str) -> Vec<u8> {
        format!("\x1b]8;;{uri}\x1b\\{text}\x1b]8;;\x1b\\").into_bytes()
    }

    /// A terminal fed `bytes` and the frame drawn from it.
    fn frame(rows: usize, cols: usize, bytes: &[u8]) -> (Terminal, Snapshot) {
        let mut t = Terminal::new(rows, cols, 0).expect("terminal");
        t.feed(bytes);
        let snap = t.snapshot();
        (t, snap)
    }

    /// The link at `(row, col)` as `(spans, URI)`, through fresh buffers.
    fn link(
        snap: &Snapshot,
        t: &Terminal,
        row: usize,
        col: usize,
    ) -> Option<(Vec<(usize, usize, usize)>, String)> {
        osc8_link_at(snap, t, row, col, &mut LinkBuffers::default()).map(|l| (l.spans, l.url))
    }

    #[test]
    fn a_soft_wrapped_link_is_one_link() {
        let bytes = [
            b"ab".as_slice(),
            &osc8("https://w.example/", "0123456789xyz"),
        ]
        .concat();
        let (t, snap) = frame(4, 10, &bytes);
        let want = Some((vec![(0, 2, 10), (1, 0, 5)], "https://w.example/".to_owned()));
        assert_eq!(link(&snap, &t, 0, 4), want);
        assert_eq!(link(&snap, &t, 1, 4), want, "from the second row");
        assert_eq!(link(&snap, &t, 1, 5), None, "past its end");
        assert_eq!(link(&snap, &t, 0, 1), None, "before it");
        let found = osc8_link_at(&snap, &t, 1, 0, &mut LinkBuffers::default()).expect("a link");
        assert_eq!(found.lines, (0, 1), "the rows of the soft-wrapped line");
    }

    /// Another URI ends a link; concealed cells are never part of one, even
    /// with the same URI.
    #[test]
    fn neighbouring_links_and_concealed_cells_end_a_link() {
        let mut bytes = osc8("https://a.example/", "aaa");
        bytes.extend(osc8("https://b.example/", "bbb"));
        bytes.extend_from_slice(b"\x1b[8m");
        bytes.extend(osc8("https://b.example/", "hid"));
        let (t, snap) = frame(2, 20, &bytes);
        assert_eq!(
            link(&snap, &t, 0, 1),
            Some((vec![(0, 0, 3)], "https://a.example/".to_owned()))
        );
        assert_eq!(
            link(&snap, &t, 0, 4),
            Some((vec![(0, 3, 6)], "https://b.example/".to_owned()))
        );
        assert_eq!(link(&snap, &t, 0, 7), None, "concealed");
    }

    #[test]
    fn a_wide_character_link_keeps_both_halves() {
        let (t, snap) = frame(2, 10, &osc8("https://w.example/", "中文"));
        let want = Some((vec![(0, 0, 4)], "https://w.example/".to_owned()));
        assert_eq!(link(&snap, &t, 0, 1), want, "on a second half");
        assert_eq!(link(&snap, &t, 0, 2), want);
        assert_eq!(lead_col(snap.screen(), 0, 1), 0);
        assert_eq!(lead_col(snap.screen(), 0, 2), 2);
    }

    /// The drawn frame may differ from the live screen: during a hold, or once
    /// the cell was rewritten, there is no OSC 8 link.
    #[test]
    fn a_held_or_rewritten_cell_has_no_osc8_link() {
        let (mut t, snap) = frame(2, 10, &osc8("https://a.example/", "link"));
        t.feed(b"\rplain");
        assert_eq!(link(&snap, &t, 0, 0), None, "rewritten");
        let (mut t, snap) = frame(2, 10, &osc8("https://a.example/", "link"));
        t.feed(b"\x1b[?2026h");
        assert_eq!(link(&snap, &t, 0, 0), None, "held");
    }
}
