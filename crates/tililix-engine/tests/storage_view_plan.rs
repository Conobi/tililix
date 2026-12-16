//! The viewport plan: what rows a frame shows, which it keeps, where it starts.

mod history_support;
mod reader_support;
use reader_support::*;
use tililix_engine::storage::block::LinkOwned;
use tililix_engine::storage::{
    Anchor, AnchorPolicy, Attrs, BlockCache, Cell, CellAttrs, Gen, HeldRow, LinkId, Pos, RowFlags,
    RowSink, RowUid, Style, StyleId, ViewTop, DEFAULT_CACHE_BYTES, UNSEEN,
};

/// A sink that records what it is given (tests implement `RowSink` themselves: it is public).
/// Frame-local ids are indexes into its own vectors; `push_frozen` reads the text back through them.
#[derive(Default)]
struct Rows {
    items: Vec<Item>,
    clusters: Vec<String>,
    styles: Vec<Style>,
    links: Vec<LinkOwned>,
}

#[derive(Debug, PartialEq)]
enum Item {
    Copy(u64),
    Keep(u64),
    Frozen(String),
    Blank,
    Corrupt,
}

impl RowSink for Rows {
    fn push_live_copy(&mut self, uid: RowUid, _changed_at: u64, _flags: RowFlags, _cells: &[Cell]) {
        self.items.push(Item::Copy(uid.get()));
    }
    fn push_live_keep(&mut self, uid: RowUid) {
        self.items.push(Item::Keep(uid.get()));
    }
    fn push_frozen(&mut self, _flags: RowFlags, cells: &[Cell]) {
        let text = cells
            .iter()
            .filter_map(|c| match (c.scalar(), c.content().cluster_index()) {
                (Some(ch), _) => Some(ch.to_string()),
                (None, Some(i)) => self.clusters.get(usize::try_from(i).ok()?).cloned(),
                (None, None) => None,
            })
            .collect::<String>();
        self.items.push(Item::Frozen(text.trim_end().to_owned()));
    }
    fn push_blank(&mut self) {
        self.items.push(Item::Blank);
    }
    fn push_corrupt(&mut self) {
        self.items.push(Item::Corrupt);
    }
    fn local_style(&mut self, style: &Style) -> StyleId {
        self.styles.push(*style);
        StyleId::DEFAULT // this sink ignores styles; the style test reads `styles`
    }
    fn local_cluster(&mut self, text: &str) -> u32 {
        self.clusters.push(text.to_owned());
        u32::try_from(self.clusters.len() - 1).unwrap()
    }
    fn local_link(&mut self, link: &LinkOwned) -> LinkId {
        self.links.push(link.clone());
        LinkId::NONE
    }
}

fn plan_and_fill(rig: &mut Rig, top: ViewTop, rows: u16, held: &[HeldRow], seen: Gen) -> Rows {
    let plan = rig.s.plan_view(top, rows, held, seen);
    let mut sink = Rows::default();
    plan.fill(&mut BlockCache::new(DEFAULT_CACHE_BYTES), &mut sink)
        .unwrap();
    sink
}

#[test]
fn follow_shows_the_last_rows_of_history_and_the_live_grid() {
    let mut rig = Rig::new(5, 20).small_blocks(8);
    for i in 0..100 {
        rig.line(&format!("row {i:03}"));
    }
    // 100 lines on 5 rows: lines 0..95 scrolled out, 96..99 and a blank row are live
    let got = plan_and_fill(&mut rig, ViewTop::Follow, 8, &[], UNSEEN);
    assert_eq!(got.items.len(), 8);
    let hist: Vec<_> = (93..96)
        .map(|i| Item::Frozen(format!("row {i:03}")))
        .collect();
    assert_eq!(got.items[..3], hist[..]);
    assert!(got.items[3..].iter().all(|i| matches!(i, Item::Copy(_))));
}

#[test]
fn a_taller_window_than_the_content_is_blank_padded_at_the_top() {
    let mut rig = Rig::new(4, 20);
    rig.line("only");
    let got = plan_and_fill(&mut rig, ViewTop::Follow, 9, &[], UNSEEN);
    assert_eq!(got.items.len(), 9);
    assert!(
        got.items[..5].iter().all(|i| *i == Item::Blank),
        "nothing is stored: five rows above the grid"
    );
    assert!(got.items[5..].iter().all(|i| matches!(i, Item::Copy(_))));
}

/// Catches: keeping a live row by uid alone: a row rewritten after the held stamp must be copied.
#[test]
fn a_held_row_is_kept_only_while_unchanged() {
    let mut rig = Rig::new(4, 20);
    rig.line("aaa");
    let seen = rig.s.begin_capture();
    let held = live_held_rows(&rig, seen);
    let again = plan_and_fill(&mut rig, ViewTop::Follow, 4, &held, seen);
    assert!(again.items.iter().all(|i| matches!(i, Item::Keep(_))));
    print_at(&mut rig, 0, "b");
    let after = plan_and_fill(&mut rig, ViewTop::Follow, 4, &held, seen);
    assert!(
        matches!(after.items[0], Item::Copy(_)),
        "row 0 was rewritten"
    );
    assert!(after.items[1..].iter().all(|i| matches!(i, Item::Keep(_))));
}

#[test]
fn at_an_anchor_starts_at_the_anchors_row_and_a_dropped_anchor_follows() {
    let mut rig = Rig::new(4, 20).small_blocks(8);
    for i in 0..60 {
        rig.line(&format!("row {i:03}"));
    }
    rig.s.settle(&rig.t);
    let first = rig.s.frozen().first_line();
    let a: Anchor = rig
        .s
        .track(
            Pos {
                line: first.saturating_add(10),
                off: 0,
            },
            AnchorPolicy::DropOnChange,
        )
        .unwrap();
    let got = plan_and_fill(&mut rig, ViewTop::At(a), 3, &[], UNSEEN);
    assert_eq!(got.items[0], Item::Frozen("row 010".into()));
    rig.s.untrack(a);
    let fallback = plan_and_fill(&mut rig, ViewTop::At(a), 3, &[], UNSEEN);
    let follow = plan_and_fill(&mut rig, ViewTop::Follow, 3, &[], UNSEEN);
    assert_eq!(fallback.items, follow.items);
}

#[test]
fn a_corrupt_block_shows_corrupt_rows_not_an_error() {
    let mut rig = Rig::new(4, 20).small_blocks(8);
    for i in 0..40 {
        rig.line(&format!("row {i:03}"));
    }
    rig.s.settle(&rig.t);
    let first = rig.s.frozen().first_line();
    corrupt_and_republish(&mut rig, 0); // lines first .. first + 8
    let a = rig
        .s
        .track(
            Pos {
                line: first,
                off: 0,
            },
            AnchorPolicy::DropOnChange,
        )
        .unwrap();
    let got = plan_and_fill(&mut rig, ViewTop::At(a), 8, &[], UNSEEN);
    assert_eq!(got.items.len(), 8);
    assert!(got.items.iter().all(|i| *i == Item::Corrupt));
}

/// Catches: a fill that decodes a block per row (each stored row looked up on its own, without
/// the cache), which makes a redraw cost a whole window of block decodes.
#[test]
fn a_viewport_redraw_decodes_at_most_two_blocks() {
    let mut rig = Rig::new(24, 80); // default block size
    for i in 0..5000 {
        rig.line(&format!("line {i:05} the quick brown fox"));
    }
    rig.s.settle(&rig.t);
    // an anchor 100 sealed lines above the end of the sealed history: a window of 24 rows is sealed
    let sealed_end = rig.s.history().sealed_end().get();
    let a = rig
        .s
        .track(
            Pos {
                line: id_at(sealed_end - 100),
                off: 0,
            },
            AnchorPolicy::DropOnChange,
        )
        .unwrap();
    let plan = rig.s.plan_view(ViewTop::At(a), 24, &[], UNSEEN);
    let mut cache = BlockCache::new(DEFAULT_CACHE_BYTES);
    let mut sink = Rows::default();
    plan.fill(&mut cache, &mut sink).unwrap();
    assert_eq!(sink.items.len(), 24);
    assert!(sink.items.iter().all(|i| matches!(i, Item::Frozen(_))));
    // at least one decode: a fill that bypassed the caller's cache would leave it at zero
    assert!((1..=2).contains(&cache.decodes()), "{}", cache.decodes());
}

#[test]
fn a_wide_cluster_and_a_style_run_reach_the_sink_with_local_ids() {
    let mut rig = Rig::new(4, 30).small_blocks(2);
    let bold = Style {
        attrs: Attrs::default().with_bold(true),
        ..Style::default()
    };
    let bold_id = rig.t.intern_style(bold);
    rig.line("seed"); // row 0, overwritten below: a wide cell (cols 0-1), a cluster, a bold `z`
    let g = rig.s.grid_mut();
    let _ = g.put(0, 0, '\u{4e16}', 2, bold_id, CellAttrs::NONE);
    let _ = g.put_cluster(
        &mut rig.t,
        0,
        2,
        "e\u{301}",
        1,
        StyleId::DEFAULT,
        CellAttrs::NONE,
    );
    let _ = g.put_ascii(0, 3, b"z", bold_id, CellAttrs::NONE);
    rig.lines(8, "t");
    rig.s.settle(&rig.t);
    let first = rig.s.frozen().first_line();
    let a = rig
        .s
        .track(
            Pos {
                line: first,
                off: 0,
            },
            AnchorPolicy::DropOnChange,
        )
        .unwrap();
    let got = plan_and_fill(&mut rig, ViewTop::At(a), 1, &[], UNSEEN);
    assert_eq!(got.items, vec![Item::Frozen("\u{4e16}e\u{301}z".into())]);
    assert_eq!(
        got.clusters,
        vec!["e\u{301}".to_owned()],
        "the multi-scalar cluster went through local_cluster"
    );
    assert!(
        got.styles.contains(&bold),
        "the bold run went through local_style"
    );
}

#[test]
fn a_stored_line_wraps_at_the_plan_width_not_the_width_it_was_frozen_at() {
    let mut rig = Rig::new(4, 10).small_blocks(4);
    rig.line(&"a".repeat(35));
    rig.lines(12, "b");
    rig.s.settle(&rig.t);
    rig.resize(4, 30, false, false);
    let got = plan_and_fill(&mut rig, ViewTop::Follow, 40, &[], UNSEEN);
    let rows: Vec<_> = got
        .items
        .iter()
        .filter_map(|i| {
            if let Item::Frozen(t) = i {
                Some(t.len())
            } else {
                None
            }
        })
        .collect();
    assert!(rows.contains(&30) && rows.iter().all(|n| *n <= 30));
}

/// Every live row as a held row stamped `seen`.
pub fn live_held_rows(rig: &Rig, seen: Gen) -> Vec<HeldRow> {
    (0..rig.s.size().rows)
        .filter_map(|r| rig.s.grid().live_row(r))
        .map(|l| HeldRow {
            uid: l.uid,
            stamp: seen,
        })
        .collect()
}
