//! The sink's keys: where every row a plan produces sits in the line numbering, and the rule
//! that `fill` always produces the whole window.

mod history_support;
mod reader_support;
use reader_support::*;
use tililix_engine::storage::block::LinkOwned;
use tililix_engine::storage::{
    BlockCache, Cell, LinkId, ReadError, RowFlags, RowKey, RowSink, RowUid, Style, StyleId,
    ViewTop, DEFAULT_CACHE_BYTES, UNSEEN,
};

#[derive(Debug, PartialEq, Clone, Copy)]
enum Kind {
    Frozen,
    Live,
    Keep,
    Blank,
    Corrupt,
}

#[derive(Default)]
struct Keys {
    rows: Vec<(Kind, Option<RowKey>)>,
}

impl RowSink for Keys {
    fn push_live_copy(&mut self, _: RowUid, _: u64, _: RowFlags, _: &[Cell]) {
        self.rows.push((Kind::Live, None));
    }
    fn push_live_keep(&mut self, _: RowUid) {
        self.rows.push((Kind::Keep, None));
    }
    fn push_frozen(&mut self, _: RowFlags, _: &[Cell]) {
        self.rows.push((Kind::Frozen, None));
    }
    fn push_frozen_at(&mut self, key: RowKey, _: RowFlags, _: &[Cell]) {
        self.rows.push((Kind::Frozen, Some(key)));
    }
    fn push_live_copy_at(&mut self, key: RowKey, _: RowUid, _: u64, _: RowFlags, _: &[Cell]) {
        self.rows.push((Kind::Live, Some(key)));
    }
    fn push_live_keep_at(&mut self, key: RowKey, _: RowUid) {
        self.rows.push((Kind::Keep, Some(key)));
    }
    fn push_blank(&mut self) {
        self.rows.push((Kind::Blank, None));
    }
    fn push_corrupt(&mut self) {
        self.rows.push((Kind::Corrupt, None));
    }
    fn local_style(&mut self, _: &Style) -> StyleId {
        StyleId::DEFAULT
    }
    fn local_cluster(&mut self, _: &str) -> u32 {
        0
    }
    fn local_link(&mut self, _: &LinkOwned) -> LinkId {
        LinkId::NONE
    }
}

fn run(rig: &mut Rig, top: ViewTop, rows: u16) -> (Keys, Result<(), ReadError>) {
    let plan = rig.s.plan_view(top, rows, &[], UNSEEN);
    let mut sink = Keys::default();
    let done = plan.fill(&mut BlockCache::new(DEFAULT_CACHE_BYTES), &mut sink);
    (sink, done)
}

fn key(line: u64, start: u32) -> Option<RowKey> {
    Some(RowKey {
        line: id_at(line),
        start,
    })
}

#[test]
fn sealed_rows_carry_their_line_and_the_start_of_each_wrapped_row() {
    let mut rig = Rig::new(4, 20).small_blocks(8);
    rig.line("short");
    rig.line(&"x".repeat(50)); // three rows at width 20: starts 0, 20, 40
    for i in 0..40 {
        rig.line(&format!("fill {i}"));
    }
    rig.s.settle(&rig.t);
    let first = rig.s.history_state().first_line.get();
    let a = track(&mut rig, first);
    let (got, done) = run(&mut rig, ViewTop::At(a), 5);
    assert!(done.is_ok());
    let keys: Vec<_> = got.rows[..4].iter().map(|r| r.1).collect();
    assert_eq!(
        keys,
        vec![
            key(first, 0),
            key(first + 1, 0),
            key(first + 1, 20),
            key(first + 1, 40)
        ]
    );
    assert!(got.rows[..4].iter().all(|r| r.0 == Kind::Frozen));
}

/// Catches: a row start taken from the row index times the width instead of the first cluster's cell offset.
#[test]
fn a_wide_cluster_that_wraps_moves_the_next_start_by_the_columns_it_left() {
    let mut rig = Rig::new(4, 5).small_blocks(8);
    rig.line("abcd日x"); // `日` needs two cells and one is left: the rig leaves it blank
    rig.s.grid_mut().set_spacer_head(0); // the print path puts a spacer head there; row 0 is still on the grid
    for i in 0..30 {
        rig.line(&format!("n{i}"));
    }
    rig.s.settle(&rig.t);
    let first = rig.s.history_state().first_line.get();
    let a = track(&mut rig, first);
    let (got, _) = run(&mut rig, ViewTop::At(a), 2);
    assert_eq!(got.rows[0].1, key(first, 0));
    assert_eq!(
        got.rows[1].1,
        key(first, 4),
        "the head cell is not a cell of the line"
    );
}

#[test]
fn unsealed_closed_lines_carry_keys_too() {
    let mut rig = Rig::new(4, 20); // default limits: the lines stay in the unsealed tail
    for i in 0..9 {
        rig.line(&format!("row {i}"));
    }
    rig.s.settle(&rig.t); // freeze the pending rows; the default block size keeps them unsealed
    let first = rig.s.history_state().first_line.get();
    let a = track(&mut rig, first);
    let (got, _) = run(&mut rig, ViewTop::At(a), 6);
    assert_eq!(got.rows[0], (Kind::Frozen, key(first, 0)));
    assert_eq!(got.rows[1], (Kind::Frozen, key(first + 1, 0)));
}

#[test]
fn live_and_pending_rows_carry_the_keys_live_keys_would_give() {
    let mut rig = Rig::new(4, 20);
    for i in 0..12 {
        rig.line(&format!("row {i}"));
    }
    let mut live_keys = Vec::new();
    rig.s.live_keys(&mut live_keys);
    let (got, _) = run(&mut rig, ViewTop::Follow, 4);
    let keys: Vec<_> = got.rows.iter().map(|r| r.1).collect();
    assert_eq!(keys, live_keys.into_iter().map(Some).collect::<Vec<_>>());
    assert!(got.rows.iter().all(|r| r.0 == Kind::Live));
}

/// Catches: `fill` returning at the first error and leaving the window short.
#[test]
fn a_revoked_snapshot_still_yields_the_whole_window() {
    let mut rig = Rig::new(4, 20).small_blocks(8);
    for i in 0..60 {
        rig.line(&format!("row {i}"));
    }
    rig.s.settle(&rig.t);
    // lines of the unsealed tail are copied into the plan: they survive a revocation
    let st = rig.s.history_state();
    let tail = usize::try_from(st.frozen_end.get() - st.sealed_end.get()).expect("tail");
    let plan = rig.s.plan_view(ViewTop::Follow, 12, &[], UNSEEN);
    rig.s.erase_scrollback(); // ED 3 revokes every snapshot, the plan's included
    let mut sink = Keys::default();
    let done = plan.fill(&mut BlockCache::new(DEFAULT_CACHE_BYTES), &mut sink);
    assert_eq!(done, Err(ReadError::Revoked));
    assert_eq!(sink.rows.len(), 12, "the window is complete");
    assert_eq!(
        sink.rows.iter().filter(|r| r.0 == Kind::Blank).count(),
        8 - tail
    );
    assert_eq!(
        sink.rows.iter().filter(|r| r.0 == Kind::Frozen).count(),
        tail
    );
    assert_eq!(sink.rows.iter().filter(|r| r.0 == Kind::Live).count(), 4);
}

#[test]
fn a_corrupt_block_still_yields_the_whole_window() {
    let mut rig = Rig::new(4, 20).small_blocks(8);
    for i in 0..60 {
        rig.line(&format!("row {i}"));
    }
    rig.s.settle(&rig.t);
    corrupt_and_republish(&mut rig, 1);
    let (got, done) = run(&mut rig, ViewTop::Follow, 12);
    assert!(
        done.is_ok(),
        "a corrupt block is a marker row, not an error"
    );
    assert_eq!(got.rows.len(), 12);
}

fn track(rig: &mut Rig, line: u64) -> tililix_engine::storage::Anchor {
    use tililix_engine::storage::{AnchorPolicy, Pos};
    rig.s
        .track_host(
            Pos {
                line: id_at(line),
                off: 0,
            },
            AnchorPolicy::DropOnChange,
        )
        .expect("track")
}
