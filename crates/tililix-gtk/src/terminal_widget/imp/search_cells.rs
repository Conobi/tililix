//! Resolving the visible search matches to cells at frame time. The match set names matches by
//! line and byte; the cells come from the engine's `MarkResolver` (primary screen, off the
//! terminal lock) or from the frame's own rows (alternate screen), so a resize or a reflow never
//! leaves a highlight on the wrong cell.

use tililix_core::search::matcher::Key;
use tililix_core::search::store::LineId;
use tililix_core::search::MarkView;
use tililix_engine::readers::frame::Frame;
use tililix_engine::readers::search::{
    locate_joined_byte, LineMarks, MarkResolver, ResolveLimits, ResolveStep, SearchCells, SearchRun,
};
use tililix_engine::storage::{Cell, ScreenKey};

use super::search::{eid, Placed, SearchState};

/// Matches resolved to exact cells in one frame; the rest get whole rows.
const DRAW_MATCH_CAP: usize = 256;

/// Steps one frame spends resolving: each handles a bounded number of lines, and the frame
/// shows at most its rows' worth of them.
const RESOLVE_STEPS: usize = 64;

/// `((row, col), (row, col))`: the first and last cell of a match, inclusive.
type Span = ((usize, usize), (usize, usize));

/// The spans of the matches in view, the selected one apart.
#[derive(Default)]
struct Spans {
    spans: Vec<Span>,
    selected: Option<Span>,
}

/// The cells of the matches `lines_in_view` yields, given how to place a byte:
/// `place(line, offsets)` answers one `(row, col)` per ascending offset.
/// `needle_len` bytes long, `selected` the current match if it is drawn from
/// here, `cols` the grid's width; matches past [`DRAW_MATCH_CAP`] become whole rows.
fn collect_cells<'a>(
    lines: impl Iterator<Item = (LineId, &'a [Key])>,
    needle_len: u64,
    selected: Option<Key>,
    cols: usize,
    mut skip: impl FnMut(LineId) -> bool,
    place: &mut impl FnMut(LineId, &[u64]) -> Vec<Option<(usize, usize)>>,
) -> Spans {
    let mut cells = Spans::default();
    let mut budget = DRAW_MATCH_CAP;
    for (line, keys) in lines {
        if skip(line) {
            continue;
        }
        if keys.len() > budget {
            budget = 0;
            if let Some(Some((row, _))) = place(line, &[u64::from(keys[0].byte)]).first() {
                cells
                    .spans
                    .push(((*row, 0), (*row, cols.saturating_sub(1))));
            }
            continue;
        }
        budget -= keys.len();
        let mut offsets: Vec<u64> = keys
            .iter()
            .flat_map(|k| [u64::from(k.byte), u64::from(k.byte) + needle_len - 1])
            .collect();
        offsets.sort_unstable();
        offsets.dedup();
        let found = place(line, &offsets);
        let at = |offset: u64| {
            let i = offsets.binary_search(&offset).ok()?;
            found.get(i).copied().flatten()
        };
        for key in keys {
            let byte = u64::from(key.byte);
            let (Some(start), Some(end)) = (at(byte), at(byte + needle_len - 1)) else {
                continue;
            };
            let span: Span = (start, end);
            if selected == Some(*key) {
                cells.selected = Some(span);
            }
            cells.spans.push(span);
        }
    }
    cells
}

/// The runs of `span` on `frame`, one per row it crosses, clamped to the frame.
fn push_runs(frame: &Frame, span: Span, out: &mut Vec<SearchRun>) {
    let ((r0, c0), (r1, c1)) = span;
    let cols = frame.cols().saturating_sub(1);
    for row in r0..=r1.min(frame.rows().saturating_sub(1)) {
        out.push(SearchRun {
            row,
            first: if row == r0 { c0 } else { 0 },
            last: if row == r1 { c1 } else { cols },
        });
    }
}

/// The selected match as `placed` found it, as runs of `frame`: its rows count from the first
/// row of its line, and the frame row holding the match's first byte (by the rows' own offsets
/// into the line) is where they start, so a match deep in a line that starts above the frame
/// still shows.
fn placed_runs(frame: &Frame, p: &Placed) -> Vec<SearchRun> {
    let (line, byte) = (p.key.line, p.key.byte);
    let holds = |r: usize| {
        frame
            .row(r)
            .key()
            .is_some_and(|k| k.line.get() == line && u64::from(k.start) <= u64::from(byte))
    };
    let Some(first) = (0..frame.rows()).rev().find(|&r| holds(r)) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for row in p.start.0..=p.end.0 {
        let Ok(delta) = usize::try_from(row - p.start.0) else {
            break;
        };
        let fr = first.saturating_add(delta);
        if fr >= frame.rows() || (delta > 0 && !frame.row(fr - 1).wraps()) {
            break;
        }
        let last = if row == p.end.0 {
            usize::from(p.end.1)
        } else {
            frame.cols().saturating_sub(1)
        };
        out.push(SearchRun {
            row: fr,
            first: if row == p.start.0 {
                usize::from(p.start.1)
            } else {
                0
            },
            last,
        });
    }
    out
}

impl super::TerminalWidget {
    /// The matches in `frame`'s view as cells, `None` when there is nothing to draw (no card,
    /// no matches, or a frame the history has moved past: the next draw asks again). Tail
    /// matches count only for the feeds they were read at (`fed`). Records the view the marks
    /// follow.
    pub(super) fn search_cells_for(&self, frame: &Frame, fed: u64) -> Option<SearchCells> {
        let s: &SearchState = &self.search;
        if !s.open.get() {
            return None;
        }
        match frame.screen_key() {
            ScreenKey::Primary => self.primary_cells(frame, fed),
            ScreenKey::Alternate => self.alternate_cells(frame, fed),
        }
    }

    /// The primary screen's matches: the visible lines' marks through a `MarkResolver` over a
    /// history snapshot, taken under a brief lock hold and read without it.
    fn primary_cells(&self, frame: &Frame, fed: u64) -> Option<SearchCells> {
        let s: &SearchState = &self.search;
        let vp = frame.viewport();
        let layout = u64::from(vp.width);
        s.view_seen.set(Some(MarkView {
            pruned: 0,
            total: vp.total,
            len: vp.len,
            layout,
        }));
        s.view_base.set(vp.base.get());
        let latest = s.latest.borrow();
        let update = latest
            .as_ref()
            .filter(|u| u.screen == ScreenKey::Primary && !u.matches.is_empty())?;
        let needle_len = u32::try_from(s.latest_len.get()).ok().filter(|&n| n > 0)?;
        let (first, last) = frame.view_lines()?;
        let (first, last) = (first.get(), last.get());
        let guard = self.shared.borrow().clone()?.history_guard()?;
        let tail_fresh = update.content == fed;
        let sealed_end = guard.snapshot.sealed_end().get();
        let marks: Vec<LineMarks> = update
            .matches
            .lines_in_view(first..last.saturating_add(1))
            .filter(|(line, _)| *line < sealed_end || tail_fresh)
            .map(|(line, keys)| LineMarks {
                line: eid(line),
                matches: keys
                    .iter()
                    .map(|k| (k.byte, k.byte.saturating_add(needle_len)))
                    .collect(),
            })
            .collect();
        let selected_key = s.selected(ScreenKey::Primary).filter(|k| {
            (first..=last).contains(&k.line)
                && (k.line < sealed_end || tail_fresh)
                && update.matches.index_of(*k).is_some()
        });
        let mut resolver = MarkResolver::new(
            frame.generation(),
            vp.base,
            guard.epoch.clone(),
            guard.seen,
            marks,
            selected_key.map(|k| (eid(k.line), k.byte)),
            ResolveLimits::DEFAULT,
        );
        let mut cache = s.cache_mut();
        let mut cells = None;
        for _ in 0..RESOLVE_STEPS {
            match resolver.step(frame, &guard.snapshot, &mut cache) {
                ResolveStep::More => {}
                ResolveStep::Done(done) => {
                    cells = Some(done);
                    break;
                }
                _ => return None,
            }
        }
        let mut cells = cells?;
        // The current match is drawn from where navigation placed it, exactly even when the
        // cap went to whole rows or its line is too long for a frame. Placed for another width
        // or base, or never: locate it again from an idle, once.
        if let Some(key) = selected_key {
            if cells.selected.is_empty() {
                match s
                    .placed
                    .get()
                    .filter(|p| p.key == key && p.layout == layout && p.base == vp.base.get())
                {
                    Some(placed) => cells.selected = placed_runs(frame, &placed),
                    None => s
                        .relocate
                        .set((s.relocated.get() != Some((key, layout))).then_some((key, layout))),
                }
            }
        }
        Some(cells)
    }

    /// The alternate screen's matches as cells, read off the frame's rows (the screen has no
    /// history): a match's line is the screen row its logical line starts on, its byte an offset
    /// into the soft-wrapped rows joined. Only for the feeds the matches were read at (`fed`).
    fn alternate_cells(&self, frame: &Frame, fed: u64) -> Option<SearchCells> {
        let s: &SearchState = &self.search;
        let rows = frame.rows();
        s.view_seen.set(Some(MarkView {
            pruned: 0,
            total: rows as u64,
            len: rows as u64,
            layout: 0,
        }));
        s.view_base.set(0);
        let latest = s.latest.borrow();
        let update = latest.as_ref().filter(|u| {
            u.screen == ScreenKey::Alternate && !u.matches.is_empty() && u.content == fed
        })?;
        let needle_len = u64::try_from(s.latest_len.get()).ok().filter(|&n| n > 0)?;
        let found = collect_cells(
            update.matches.lines_in_view(0..rows as u64),
            needle_len,
            s.selected(ScreenKey::Alternate),
            frame.cols(),
            |_| false,
            &mut |line, offsets| {
                let Ok(first) = usize::try_from(line) else {
                    return vec![None; offsets.len()];
                };
                if first >= rows {
                    return vec![None; offsets.len()];
                }
                let mut at = first;
                let mut group = vec![at];
                while frame.row(at).wraps() && at + 1 < rows {
                    at += 1;
                    group.push(at);
                }
                let pairs: Vec<(&[Cell], bool)> = group
                    .iter()
                    .map(|&r| (frame.row(r).cells(), frame.row(r).wraps()))
                    .collect();
                let cluster = |i: usize, c: &Cell| {
                    let r = group.get(i).copied().unwrap_or(first);
                    u32::try_from(frame.cluster(r, c).len()).unwrap_or(u32::MAX)
                };
                offsets
                    .iter()
                    .map(|&byte| {
                        let (i, col) = locate_joined_byte(&pairs, byte, &cluster)?;
                        Some((first + i, col))
                    })
                    .collect()
            },
        );
        let mut cells = SearchCells {
            generation: frame.generation(),
            matches: Vec::new(),
            selected: Vec::new(),
        };
        for span in &found.spans {
            push_runs(frame, *span, &mut cells.matches);
        }
        if let Some(span) = found.selected {
            push_runs(frame, span, &mut cells.selected);
        }
        Some(cells)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Places byte `b` of every line at row `line`, column `b`.
    fn straight(line: LineId, offsets: &[u64]) -> Vec<Option<(usize, usize)>> {
        offsets
            .iter()
            .map(|&b| Some((line as usize, b as usize)))
            .collect()
    }

    /// Keys of `line` at each of `bytes`.
    fn keys(line: LineId, bytes: impl IntoIterator<Item = u32>) -> Vec<Key> {
        bytes.into_iter().map(|byte| Key { line, byte }).collect()
    }

    #[test]
    fn a_match_spans_from_its_first_byte_to_its_last() {
        let on_four = keys(4, [2, 9]);
        let cells = collect_cells(
            [(4u64, &on_four[..])].into_iter(),
            3,
            Some(Key { line: 4, byte: 9 }),
            80,
            |_| false,
            &mut straight,
        );
        assert_eq!(cells.spans, vec![((4, 2), (4, 4)), ((4, 9), (4, 11))]);
        assert_eq!(cells.selected, Some(((4, 9), (4, 11))));
    }

    #[test]
    fn matches_past_the_cap_fall_back_to_whole_rows() {
        let many = keys(1, 0..300);
        let (first, last) = (keys(0, [1]), keys(2, [1]));
        let cells = collect_cells(
            [(0u64, &first[..]), (1, &many[..]), (2, &last[..])].into_iter(),
            1,
            None,
            40,
            |_| false,
            &mut straight,
        );
        assert_eq!(cells.spans[0], ((0, 1), (0, 1)), "exact while room is left");
        assert_eq!(cells.spans[1], ((1, 0), (1, 39)), "the whole row");
        assert_eq!(cells.spans[2], ((2, 0), (2, 39)), "the cap stays spent");
        assert_eq!(cells.spans.len(), 3);
    }

    #[test]
    fn skipped_lines_and_unplaceable_bytes_draw_nothing() {
        let (one, two) = (keys(1, [0]), keys(2, [0]));
        let cells = collect_cells(
            [(1u64, &one[..]), (2, &two[..])].into_iter(),
            2,
            None,
            80,
            |line| line == 1,
            &mut |_, offsets| vec![None; offsets.len()],
        );
        assert!(cells.spans.is_empty());
    }
}
