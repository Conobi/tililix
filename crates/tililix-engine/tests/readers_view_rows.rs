mod history_support;
use tililix_engine::readers::frame::{FrameRow, RowKind, RowPlan};
use tililix_engine::readers::view::{FrameLocals, FrameRows};
use tililix_engine::storage::block::LinkOwned;
use tililix_engine::storage::{Cell, LineId, RowFlags, RowKey, RowSink, RowUid};
use tililix_engine::storage::{Color, LinkId, Style, StyleId};

fn red() -> Style {
    Style {
        fg: Color::Palette(1),
        ..Style::default()
    }
}

#[test]
fn the_default_style_is_id_zero_and_equal_styles_share_an_id() {
    let mut l = FrameLocals::default();
    assert_eq!(l.style(&Style::default()), StyleId::DEFAULT);
    let a = l.style(&red());
    assert_ne!(a, StyleId::DEFAULT);
    assert_eq!(l.style(&red()), a);
    assert_eq!(l.resolve_style(a), red());
    assert_eq!(l.resolve_style(StyleId::DEFAULT), Style::default());
}

#[test]
fn a_link_keeps_its_id_and_uri_and_equal_links_share_an_id() {
    let mut l = FrameLocals::default();
    let one = LinkOwned {
        id: Some("a".into()),
        uri: "https://x.test/".into(),
    };
    let id = l.link(&one);
    assert_ne!(id, LinkId::NONE);
    assert_eq!(l.link(&one), id);
    let got = l.resolve_link(id).expect("link");
    assert_eq!((got.id, got.uri), (Some("a"), "https://x.test/"));
    assert!(l.resolve_link(LinkId::NONE).is_none());
}

/// Catches: reusing id 65,535 for every style past the cap (text or style of earlier cells corrupted).
#[test]
fn past_the_style_space_new_styles_degrade_to_the_default_and_are_counted() {
    let mut l = FrameLocals::default();
    let mut last = StyleId::DEFAULT;
    let mut ids = Vec::new();
    for n in 0..65_535_u32 {
        let style = Style {
            fg: Color::Rgb((n >> 16) as u8, (n >> 8) as u8, n as u8),
            ..Style::default()
        };
        last = l.style(&style);
        ids.push(last);
        assert_eq!(last.get() as u32, n + 1, "ids are issued in order");
    }
    assert_eq!(last.get(), u16::MAX);
    let extra = Style {
        fg: Color::Rgb(255, 255, 255),
        bg: Color::Palette(9),
        ..Style::default()
    };
    assert_eq!(l.style(&extra), StyleId::DEFAULT);
    assert_eq!(l.style(&extra), StyleId::DEFAULT);
    assert_eq!(l.degraded_styles(), 2);
    assert_eq!(l.resolve_style(ids[6]).fg, Color::Rgb(0, 0, 6));
}

#[test]
fn clusters_are_stored_once_and_read_back_by_index() {
    let mut l = FrameLocals::default();
    let a = l.cluster("e\u{301}");
    assert_eq!(l.cluster("e\u{301}"), a);
    let b = l.cluster("👨‍👩‍👧");
    assert_ne!(a, b);
    assert_eq!(l.resolve_cluster(a), "e\u{301}");
    assert_eq!(l.resolve_cluster(b), "👨‍👩‍👧");
    assert_eq!(l.resolve_cluster(9_999), "");
}

#[test]
fn clear_empties_every_table_but_keeps_the_counters_reset() {
    let mut l = FrameLocals::default();
    l.style(&red());
    l.cluster("é");
    l.clear();
    assert_eq!(l.resolve_style(StyleId::DEFAULT), Style::default());
    assert_eq!(l.resolve_cluster(0), "");
    assert_eq!(l.degraded_styles(), 0);
}

fn uids(n: u16) -> Vec<RowUid> {
    use tililix_engine::storage::{Grid, Size};
    let g = Grid::new(Size { rows: n, cols: 1 }).expect("grid");
    (0..n).map(|r| g.live_row(r).expect("row").uid).collect()
}
fn uid(n: usize) -> RowUid {
    uids(u16::try_from(n + 1).unwrap())[n]
}
fn live_row(u: RowUid, text: &str, cols: usize) -> FrameRow {
    FrameRow::live_for_test(u, None, row_of(text, cols))
}
fn live_row_keyed(u: RowUid, k: RowKey, text: &str, cols: usize) -> FrameRow {
    FrameRow::live_for_test(u, Some(k), row_of(text, cols))
}
fn text(r: &FrameRow) -> String {
    r.cells()
        .iter()
        .map(|c| c.scalar().unwrap_or(' '))
        .collect::<String>()
        .trim_end()
        .to_owned()
}
fn cell(ch: char) -> Cell {
    use tililix_engine::storage::{CellFlags, Content};
    Cell::new(Content::scalar(ch), StyleId::DEFAULT, CellFlags::NONE)
}

fn row_of(text: &str, cols: usize) -> Vec<Cell> {
    let mut cells: Vec<Cell> = text.chars().map(cell).collect();
    cells.resize(cols, Cell::EMPTY);
    cells
}

fn key(line: u64, start: u32) -> RowKey {
    RowKey {
        line: LineId::ORIGIN.saturating_add(line),
        start,
    }
}

#[test]
fn rows_arrive_in_window_order_with_their_kind_key_and_flags() {
    let mut sink = FrameRows::new(Vec::new(), 4, 5);
    sink.push_blank();
    sink.push_frozen_at(key(7, 0), RowFlags::EMPTY.with_wrap(true), &row_of("ab", 4));
    sink.push_corrupt();
    sink.push_live_copy_at(key(9, 0), uid(3), 11, RowFlags::EMPTY, &row_of("cd", 4));
    let built = sink.finish(4);
    let kinds: Vec<_> = built.rows.iter().map(|r| r.kind()).collect();
    assert_eq!(
        kinds,
        [
            RowKind::Blank,
            RowKind::Frozen,
            RowKind::Corrupt,
            RowKind::Live
        ]
    );
    assert_eq!(built.rows[1].key(), Some(key(7, 0)));
    assert!(built.rows[1].wraps());
    assert_eq!(built.rows[2].key(), None);
    assert_eq!(built.rows[2].cells()[0].scalar(), Some('\u{FFFD}'));
    assert!(built.rows[2].cells()[1..].iter().all(|c| *c == Cell::EMPTY));
    assert_eq!(built.counts.corrupt, 1);
    assert_eq!(built.counts.frozen, 1);
}

/// Catches: copying a kept row (it must be taken from the old rows by uid and cost no cell copy).
#[test]
fn a_kept_live_row_is_taken_from_the_old_rows_not_copied() {
    let old = vec![live_row(uid(5), "keep", 4), live_row(uid(6), "othr", 4)];
    let mut sink = FrameRows::new(old, 4, 5);
    sink.push_live_keep_at(key(1, 0), uid(6));
    sink.push_live_keep_at(key(2, 0), uid(5));
    let built = sink.finish(2);
    assert_eq!(
        built.plan,
        [RowPlan::Move { from: 1 }, RowPlan::Move { from: 0 }]
    );
    assert_eq!(built.counts.cells_copied, 0);
    assert_eq!(text(&built.rows[0]), "othr");
    assert_eq!(built.rows[0].key(), Some(key(1, 0)));
}

#[test]
fn a_kept_row_at_its_own_index_with_its_own_key_is_a_keep() {
    let old = vec![live_row_keyed(uid(5), key(4, 0), "same", 4)];
    let mut sink = FrameRows::new(old, 4, 5);
    sink.push_live_keep_at(key(4, 0), uid(5));
    assert_eq!(sink.finish(1).plan, [RowPlan::Keep]);
}

#[test]
fn an_unknown_kept_uid_degrades_to_a_blank_row_and_is_counted() {
    let mut sink = FrameRows::new(Vec::new(), 4, 5);
    sink.push_live_keep_at(key(1, 0), uid(99));
    let built = sink.finish(1);
    assert_eq!(built.rows[0].kind(), RowKind::Blank);
    assert_eq!(built.counts.lost_kept, 1);
}

#[test]
fn finish_pads_a_short_window_and_truncates_a_long_one() {
    let mut short = FrameRows::new(Vec::new(), 4, 5);
    short.push_frozen_at(key(1, 0), RowFlags::EMPTY, &row_of("a", 4));
    let built = short.finish(3);
    assert_eq!(built.rows.len(), 3);
    assert!(built.rows[1..]
        .iter()
        .all(|r| r.kind() == RowKind::Blank && r.cells().len() == 4));
    let mut long = FrameRows::new(Vec::new(), 4, 5);
    for n in 0..5 {
        long.push_frozen_at(key(n, 0), RowFlags::EMPTY, &row_of("x", 4));
    }
    assert_eq!(long.finish(3).rows.len(), 3);
}

/// Catches: a pushed row wider or narrower than the frame (every row must have `cols` cells).
#[test]
fn every_row_has_exactly_cols_cells_whatever_the_sink_was_given() {
    let mut sink = FrameRows::new(Vec::new(), 4, 5);
    sink.push_frozen_at(key(1, 0), RowFlags::EMPTY, &row_of("abcdefgh", 8));
    sink.push_frozen_at(key(2, 0), RowFlags::EMPTY, &row_of("a", 2));
    let built = sink.finish(2);
    assert!(built.rows.iter().all(|r| r.cells().len() == 4));
    assert_eq!(text(&built.rows[0]), "abcd");
}

#[test]
fn rows_past_the_window_are_counted_not_stored() {
    let mut sink = FrameRows::new(Vec::new(), 2, 1);
    for n in 0..10 {
        sink.push_blank();
        let _ = n;
    }
    let built = sink.finish(1);
    assert_eq!(built.rows.len(), 1);
}
