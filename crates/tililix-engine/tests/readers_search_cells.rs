mod view_support;
use tililix_engine::readers::frame::Frame;
use tililix_engine::readers::search::{locate_joined_byte, SearchRun};
use tililix_engine::storage::{
    BlockCache, HistorySnapshot, LineId, LineResume, Pos, ReadLimits, Wide, DEFAULT_CACHE_BYTES,
};
use view_support::*;
/// Catches: byte columns that drift from the text `read_lines` returns (a highlight on the wrong characters).
#[test]
fn byte_columns_agree_with_read_lines_for_every_cell_kind() {
    let mut v = VRig::new(6, 12);
    for text in [
        "plain",
        "日本語 wide",
        "e\u{301}x cluster",
        "a\u{10EEEE}b",
        "tail   ",
        "👨‍👩‍👧 end",
    ] {
        v.line(text);
    }
    v.lines(30, "fill ");
    v.settle();
    let a = v.anchor_on_line(0);
    v.capture_at(a, 6);
    let hs = v.h.s.history();
    let mut cache = BlockCache::new(DEFAULT_CACHE_BYTES);
    for r in 0..6 {
        let line = v.frame.row(r).key().unwrap().line;
        let text = read_one(&hs, &mut cache, line);
        let mut cols = Vec::new();
        v.frame.row_byte_columns(r, &mut cols);
        assert_eq!(cols.len(), v.frame.cols(), "one offset per column");
        for (c, off) in cols.iter().enumerate() {
            let cell = &v.frame.row(r).cells()[c];
            let want = match (cell.scalar(), cell.cluster_index()) {
                (Some('\u{10EEEE}'), _) => Some(" ".to_owned()),
                (Some(ch), _) if cell.wide() == Wide::Narrow || cell.wide() == Wide::Wide => {
                    Some(ch.to_string())
                }
                (None, Some(_)) => Some(v.frame.cluster(r, cell).to_owned()),
                _ => None, // spacers and empty cells: no text of their own
            };
            if let Some(want) = want {
                if *off as usize >= text.len() {
                    // only a blank may lie past the trimmed end of the line
                    assert!(
                        want.trim().is_empty(),
                        "row {r} col {c}: {want:?} past {text:?}"
                    );
                    continue;
                }
                let at = text.get(*off as usize..).unwrap_or("");
                assert!(
                    at.starts_with(&want),
                    "row {r} col {c}: {at:?} should start with {want:?} in {text:?}"
                );
            }
        }
    }
}

#[test]
fn locate_joined_byte_walks_the_rows_of_a_wrapped_line() {
    let mut v = VRig::new(3, 6);
    v.line("abcdefgh"); // wraps at width 6
    v.capture();
    let rows: Vec<_> = (0..3)
        .map(|r| (v.frame.row(r).cells(), v.frame.row(r).wraps()))
        .collect();
    assert_eq!(locate_joined_byte(&rows, 0, &|_, _| 1), Some((0, 0)));
    assert_eq!(locate_joined_byte(&rows, 5, &|_, _| 1), Some((0, 5)));
    assert_eq!(locate_joined_byte(&rows, 6, &|_, _| 1), Some((1, 0)));
    assert_eq!(locate_joined_byte(&rows, 7, &|_, _| 1), Some((1, 1)));
    assert_eq!(
        locate_joined_byte(&rows, 8, &|_, _| 1),
        None,
        "past the text of the last row"
    );
    assert_eq!(locate_joined_byte(&rows, 99, &|_, _| 1), None);
}

fn read_one(hs: &HistorySnapshot, cache: &mut BlockCache, line: LineId) -> String {
    let mut out = String::new();
    let limits = ReadLimits {
        max_lines: 1,
        max_bytes: 1 << 20,
        max_blocks_decoded: 4,
    };
    hs.read_lines(
        Pos { line, off: 0 },
        &limits,
        LineResume::default(),
        cache,
        &mut out,
    )
    .expect("read");
    out.trim_end_matches('\n').to_owned()
}

fn run(row: usize, first: usize, last: usize) -> SearchRun {
    SearchRun { row, first, last }
}

/// A match from frame cell `a` to frame cell `b`, both inclusive, as the half-open pair of
/// positions a search hands over.
fn span(f: &Frame, a: (usize, usize), b: (usize, usize)) -> (Pos, Pos) {
    let first = f.pos_at(a.0, a.1).expect("first cell has a position");
    let last = f.pos_at(b.0, b.1).expect("last cell has a position");
    (
        first,
        Pos {
            line: last.line,
            off: last.off + 1,
        },
    )
}

fn highlighted(text: &[&str], rows: u16, cols: u16) -> VRig {
    let mut v = VRig::new(rows, cols);
    for t in text {
        v.line(t);
    }
    v.capture();
    v
}

#[test]
fn visible_search_maps_a_match_to_its_columns() {
    let v = highlighted(&["hello world"], 3, 20);
    let m = span(&v.frame, (0, 6), (0, 10));
    let cells = v
        .frame
        .visible_search(v.frame.generation(), &[m], None)
        .expect("current frame");
    assert_eq!(cells.matches, [run(0, 6, 10)]);
    assert!(cells.selected.is_empty());
}

#[test]
fn visible_search_splits_a_match_across_wrapped_rows() {
    let v = highlighted(&["aaaaaaaabbbb"], 3, 8);
    let m = span(&v.frame, (0, 6), (1, 1));
    let cells = v
        .frame
        .visible_search(v.frame.generation(), &[m], None)
        .unwrap();
    assert_eq!(cells.matches, [run(0, 6, 7), run(1, 0, 1)]);
}

#[test]
fn visible_search_skips_concealed_cells() {
    let mut v = VRig::new(3, 20);
    let hidden = v.link_style(None, "https://h.test/", true);
    v.line_with(&[("ab", D), ("xx", hidden), ("cd", D)]);
    v.capture();
    let m = span(&v.frame, (0, 0), (0, 5));
    let cells = v
        .frame
        .visible_search(v.frame.generation(), &[m], None)
        .unwrap();
    assert_eq!(
        cells.matches,
        [run(0, 0, 1), run(0, 4, 5)],
        "split around the concealed cells"
    );
    let only_hidden = span(&v.frame, (0, 2), (0, 3));
    let cells = v
        .frame
        .visible_search(v.frame.generation(), &[only_hidden], None)
        .unwrap();
    assert!(
        cells.matches.is_empty(),
        "a run made only of concealed cells disappears"
    );
}

#[test]
fn visible_search_joins_a_wide_cluster() {
    let v = highlighted(&["a日b"], 3, 10);
    let head = span(&v.frame, (0, 1), (0, 1));
    let tail = span(&v.frame, (0, 2), (0, 2));
    for m in [head, tail] {
        let cells = v
            .frame
            .visible_search(v.frame.generation(), &[m], None)
            .unwrap();
        assert_eq!(
            cells.matches,
            [run(0, 1, 2)],
            "both halves of the character"
        );
    }
}

#[test]
fn visible_search_puts_the_selected_match_first() {
    let v = highlighted(&["one two", "three"], 3, 10);
    let (a, b) = (
        span(&v.frame, (0, 0), (0, 2)),
        span(&v.frame, (1, 0), (1, 4)),
    );
    let cells = v
        .frame
        .visible_search(v.frame.generation(), &[a, b], Some(1))
        .unwrap();
    assert_eq!(cells.selected, [run(1, 0, 4)]);
    assert_eq!(
        cells.matches,
        [run(0, 0, 2), run(1, 0, 4)],
        "every match, the selected one included"
    );
}

/// Catches: the run limit dropping the selected match (it must be built first).
#[test]
fn visible_search_is_bounded_by_the_grid() {
    let v = highlighted(&["0123456789", "0123456789", "0123456789"], 3, 10);
    let singles: Vec<_> = (0..3)
        .flat_map(|r| (0..10).map(move |c| (r, c)))
        .map(|(r, c)| span(&v.frame, (r, c), (r, c)))
        .collect();
    let cells = v
        .frame
        .visible_search(v.frame.generation(), &singles, Some(29))
        .unwrap();
    assert_eq!(cells.selected, [run(2, 9, 9)]);
    assert_eq!(
        cells.selected.len() + cells.matches.len(),
        30,
        "rows x cols runs at most"
    );
}

/// Catches: highlights drawn from spans built for another capture (stale after a prune or a scroll).
#[test]
fn spans_for_an_older_generation_draw_nothing() {
    let mut v = VRig::new(4, 20);
    v.line("needle here");
    v.capture();
    let g = v.frame.generation();
    let m = span(&v.frame, (0, 0), (0, 5));
    assert_eq!(
        v.frame.visible_search(g, &[m], None).unwrap().matches.len(),
        1
    );
    v.line("more");
    v.capture();
    assert!(v.frame.visible_search(g, &[m], None).is_none());
}
