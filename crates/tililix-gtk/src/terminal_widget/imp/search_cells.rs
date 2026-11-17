//! Resolving the visible search matches to cells at frame time. The match set
//! names matches by line and byte; the cells come from the terminal's own
//! rows, in the lock hold that copies the frame (primary screen) or from the
//! copied rows (alternate screen), so a resize or a reflow never leaves a
//! highlight on the wrong cell.

use tililix_core::search::matcher::Key;
use tililix_core::search::store::LineId;
use tililix_core::search::MarkView;
use tililix_vt::lines::LineCell;
use tililix_vt::snapshot::{AbsSpan, ScreenKey, SearchCells, Snapshot};
use tililix_vt::Terminal;

use super::search::SearchState;

/// Matches resolved to exact cells in one frame; the rest get whole rows.
const DRAW_MATCH_CAP: usize = 256;

/// Rows one `locate_bytes` call formats for a drawn line: a match deeper into
/// a huge line is not drawn until it is navigated to.
const DRAW_LOCATE_ROWS: usize = 256;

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
) -> SearchCells {
    let mut cells = SearchCells::default();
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
            let span: AbsSpan = (start, end);
            if selected == Some(*key) {
                cells.selected = Some(span);
            }
            cells.spans.push(span);
        }
    }
    cells
}

impl super::TerminalWidget {
    /// The primary screen's matches in `snap`'s view as cells, resolved under
    /// the lock `t` the frame holds: `row_line` of the view's first and last
    /// rows, the match set's lines between them, one `locate_bytes` per line.
    /// Tail matches count only for the feeds they were read at (`fed`).
    /// `None` when there is nothing to draw. Records the view the marks follow.
    pub(super) fn primary_search_cells(
        &self,
        t: &Terminal,
        fed: u64,
        snap: &Snapshot,
    ) -> Option<SearchCells> {
        let s: &SearchState = &self.search;
        if !s.open.get() || snap.screen_key() != ScreenKey::Primary {
            return None;
        }
        let latest = s.latest.borrow();
        let update = latest
            .as_ref()
            .filter(|u| u.screen == ScreenKey::Primary && !u.matches.is_empty())?;
        let needle_len = u64::try_from(s.latest_len.get()).ok().filter(|&n| n > 0)?;
        let vp = snap.viewport();
        let state = t.line_state().ok()?;
        let layout = t.reflow_state().layout_generation;
        s.view_seen.set(Some(MarkView {
            pruned: state.rows_pruned,
            total: vp.total,
            len: vp.len,
            layout,
        }));
        let (first, last) = t.view_lines(state.rows_pruned, vp.offset, vp.len)?;
        let tail_fresh = update.content == fed;
        let mut place = |line: LineId, offsets: &[u64]| {
            let mut out = vec![LineCell::Pruned; offsets.len()];
            let located = match t.locate_bytes(line, offsets, None, DRAW_LOCATE_ROWS, &mut out) {
                Ok(Some(done)) => done.located,
                _ => 0,
            };
            out.iter()
                .take(located)
                .map(|cell| cell.on_screen(state.rows_pruned))
                .chain(std::iter::repeat(None))
                .take(offsets.len())
                .collect()
        };
        let mut cells = collect_cells(
            update.matches.lines_in_view(first..last + 1),
            needle_len,
            None,
            t.cols(),
            |line| line >= state.end_line && !tail_fresh,
            &mut place,
        );
        // The current match is drawn from where navigation placed it, exactly
        // even when the cap went to whole rows or its line is too long for a
        // frame's locate. Placed for another layout, or never: locate it
        // again from an idle, once.
        if let Some(key) = s.selected(ScreenKey::Primary) {
            let fresh = key.line < state.end_line || tail_fresh;
            if fresh && (first..=last).contains(&key.line) && update.matches.index_of(key).is_some()
            {
                let layout = t.reflow_state().layout_generation;
                match s
                    .placed
                    .get()
                    .filter(|p| p.key == key && p.layout == layout)
                {
                    Some(placed) => {
                        cells.selected = placed
                            .start
                            .on_screen(state.rows_pruned)
                            .zip(placed.end.on_screen(state.rows_pruned));
                    }
                    None => s
                        .relocate
                        .set((s.relocated.get() != Some((key, layout))).then_some((key, layout))),
                }
            }
        }
        Some(cells)
    }

    /// The alternate screen's matches as cells, read off the copied rows (the
    /// screen has no history): a match's line is the screen row its logical
    /// line starts on, its byte an offset into the soft-wrapped rows joined.
    /// Only for the feeds the matches were read at (`fed`).
    pub(super) fn alternate_search_cells(&self, fed: u64, snap: &Snapshot) -> Option<SearchCells> {
        let s: &SearchState = &self.search;
        if !s.open.get() || snap.screen_key() != ScreenKey::Alternate {
            return None;
        }
        let rows = snap.rows();
        s.view_seen.set(Some(MarkView {
            pruned: 0,
            total: rows as u64,
            len: rows as u64,
            layout: 0,
        }));
        let latest = s.latest.borrow();
        let update = latest.as_ref().filter(|u| {
            u.screen == ScreenKey::Alternate && !u.matches.is_empty() && u.content == fed
        })?;
        let needle_len = u64::try_from(s.latest_len.get()).ok().filter(|&n| n > 0)?;
        Some(collect_cells(
            update.matches.lines_in_view(0..rows as u64),
            needle_len,
            s.selected(ScreenKey::Alternate),
            snap.cols(),
            |_| false,
            &mut |line, offsets| {
                let Ok(first) = usize::try_from(line) else {
                    return vec![None; offsets.len()];
                };
                offsets
                    .iter()
                    .map(|&byte| snap.locate_joined_byte(first, usize::try_from(byte).ok()?))
                    .collect()
            },
        ))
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
