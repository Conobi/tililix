//! The row recipe the marks use: sealed lines from the snapshot, tail lines from `lines_from`,
//! both counted from the snapshot's first line.

mod search_support;

use search_support::{
    all_line_ids, brute_force_row, brute_force_rows, engine_with_numbered_lines, engine_with_prune,
    pruned_line_id, ERig,
};
use tililix_engine::engine::Engine;
use tililix_engine::storage::{BlockCache, LineId, RowSpan, ScreenKey, DEFAULT_CACHE_BYTES};

/// The first row of `line` by the recipe: no `sealed +` for a tail line.
fn recipe_row(e: &mut Engine, width: u16, line: LineId) -> u64 {
    let mut cache = BlockCache::new(DEFAULT_CACHE_BYTES);
    let snap = e.history_snapshot();
    let sealed_end = snap.sealed_end();
    if line < sealed_end {
        let r = snap
            .rows_of_lines(width, line..line.saturating_add(1), &mut cache)
            .expect("sealed rows");
        return r.first_row;
    }
    let screen = e.screens().get(ScreenKey::Primary);
    let tail = screen
        .lines_from(e.screens().tables(), sealed_end, usize::MAX)
        .expect("tail");
    let r = tail
        .rows_of_lines(width, line..line.saturating_add(1), &mut cache)
        .expect("tail rows");
    r.first_row
}

#[test]
fn the_recipe_equals_the_rows_a_brute_force_walk_finds_for_sealed_and_tail_lines() {
    for width in [7_u16, 20, 80] {
        let mut e = engine_with_numbered_lines(24, width, 600);
        let lines = all_line_ids(&mut e);
        assert!(lines.len() > 500, "history holds the lines");
        let sealed_end = e.history_snapshot().sealed_end();
        assert!(lines.iter().any(|l| *l >= sealed_end), "a tail exists");
        assert!(
            lines.iter().any(|l| *l < sealed_end),
            "a sealed part exists"
        );
        let walked = brute_force_rows(&mut e);
        let missing: Vec<u64> = lines
            .iter()
            .map(|l| l.get())
            .filter(|l| !walked.contains_key(l))
            .collect();
        assert!(
            missing.is_empty(),
            "width {width}: lines never seen as a row start: {missing:?} (walked {} of {}, first {:?})",
            walked.len(),
            lines.len(),
            walked.keys().next()
        );
        for line in lines {
            assert_eq!(
                recipe_row(&mut e, width, line),
                walked[&line.get()],
                "width {width}, line {}",
                line.get()
            );
        }
    }
}

#[test]
fn a_pruned_line_answers_pruned() {
    let mut e = engine_with_prune(24, 80);
    let mut cache = BlockCache::new(DEFAULT_CACHE_BYTES);
    let snap = e.history_snapshot();
    let old = pruned_line_id(&e);
    assert!(old < snap.first_line(), "the id is below the kept history");
    let r = snap
        .rows_of_lines(80, old..old.saturating_add(1), &mut cache)
        .expect("ok");
    assert_eq!(r, RowSpan::PRUNED);
}

#[test]
fn a_line_cut_by_the_size_limit_starts_at_its_first_piece() {
    let mut v = ERig::new(24, 80);
    v.feed(&[b"x".repeat(2_600_000), b"\r\n".to_vec()].concat());
    v.push_lines(40);
    v.settle();
    let first = v.first_line();
    let width = 80;
    let mut e = v.engine;
    assert_eq!(
        recipe_row(&mut e, width, first),
        brute_force_row(&mut e, first),
        "the first piece's row is the long line's start"
    );
}
