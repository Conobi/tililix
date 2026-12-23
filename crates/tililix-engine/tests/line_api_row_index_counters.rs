//! What the row index costs, counted: block memo reads and block scans, never time. The counters
//! are process-wide, so every test here takes one lock and reads differences only.

mod history_support;
mod reader_support;
use reader_support::*;
use tililix_engine::storage::{
    scan_block_calls, state_of_calls, BlockCache, HistorySnapshot, Pos, SealedRows, WidthStep,
    DEFAULT_CACHE_BYTES,
};
use tililix_engine::sync::Mutex;

static ALONE: Mutex<()> = Mutex::new(());

/// `n` blocks of two wide lines each: every block needs a real scan at narrow widths.
fn flood(rig: &mut Rig, n: usize) {
    for i in 0..n * 2 {
        rig.line(&"\u{4e2d}".repeat(60 + i % 7));
    }
    rig.lines(4, "t");
    rig.s.settle(&rig.t);
}

fn step(snap: &HistorySnapshot, width: u16, bytes: usize) -> bool {
    let p = snap.advance_widths(
        width,
        WidthStep {
            max_scan_bytes: bytes,
        },
    );
    p.blocks_done == p.blocks_total
}

/// Catches: a scan step that walks every block from the oldest and reads each block's memo, the
/// profile's 73% in `state_of`: k steps over N blocks must cost about k + N reads, not k * N.
#[test]
fn the_scan_cursor_never_walks_from_the_oldest_block() {
    let _g = ALONE.lock().unwrap_or_else(|e| e.into_inner());
    let mut rig = Rig::new(4, 30).small_blocks(2);
    flood(&mut rig, 300);
    let snap = rig.s.history();
    let (reads0, scans0) = (state_of_calls(), scan_block_calls());
    let mut steps = 0_u64;
    while !step(&snap, 11, 40) {
        steps += 1;
        assert!(steps < 100_000, "the scan did not finish");
    }
    let reads = state_of_calls() - reads0;
    let scans = scan_block_calls() - scans0;
    assert!(steps >= 100, "the test needs many steps ({steps})");
    assert!(
        reads <= 4 * (steps + 300),
        "{reads} memo reads over {steps} steps and 300 blocks"
    );
    assert!(scans <= steps + 300 + 1, "{scans} block scans");
}

/// Catches: an index rebuilt from the oldest block after each seal, and a seal that scans.
#[test]
fn a_seal_costs_reads_for_the_new_blocks_only_and_scans_nothing() {
    let _g = ALONE.lock().unwrap_or_else(|e| e.into_inner());
    let mut rig = Rig::new(4, 30).small_blocks(2);
    flood(&mut rig, 200);
    let snap = rig.s.history();
    while !step(&snap, 11, 1 << 20) {}
    let mut cache = BlockCache::new(DEFAULT_CACHE_BYTES);
    for _ in 0..5 {
        let (reads0, scans0) = (state_of_calls(), scan_block_calls());
        flood(&mut rig, 3);
        let now = rig.s.history();
        let t = now.sealed_rows(11, &mut cache).unwrap();
        assert!(!t.exact, "the new blocks are not counted yet");
        assert_eq!(scan_block_calls(), scans0, "sealing and asking never scan");
        let reads = state_of_calls() - reads0;
        assert!(reads <= 40, "{reads} memo reads for 3 new blocks among 200");
    }
}

/// Catches: a query that reads the block memos of the whole history (O(blocks) per call), which
/// is what the wheel and the scrollbar would pay on every event.
#[test]
fn queries_on_a_counted_history_read_no_block_memo() {
    let _g = ALONE.lock().unwrap_or_else(|e| e.into_inner());
    let mut rig = Rig::new(4, 30).small_blocks(2);
    flood(&mut rig, 400);
    let snap = rig.s.history();
    while !step(&snap, 11, 1 << 20) {}
    let mut cache = BlockCache::new(DEFAULT_CACHE_BYTES);
    let _ = snap.sealed_rows(11, &mut cache).unwrap();
    let (reads0, scans0) = (state_of_calls(), scan_block_calls());
    let first = snap.first_line().get();
    for i in 0..50 {
        let t = snap.sealed_rows(11, &mut cache).unwrap();
        assert!(t.exact);
        let line = id_at(first + (i * 13) % 700);
        let _ = snap
            .row_of_pos(11, Pos { line, off: 0 }, &mut cache)
            .unwrap();
        let _ = snap
            .guess_pos_at_row(11, t.rows / 3 + i, &mut cache)
            .unwrap();
        let _ = snap.block_span(11, line).unwrap();
    }
    assert_eq!(state_of_calls() - reads0, 0, "memo reads");
    assert_eq!(scan_block_calls() - scans0, 0, "block scans");
}

/// Catches: a snapshot's scan at another width (the term search pass) taking the index over, so
/// the engine's width is then answered privately with a memo read per block.
#[test]
fn a_snapshot_scan_at_another_width_leaves_the_index_width_alone() {
    let _g = ALONE.lock().unwrap_or_else(|e| e.into_inner());
    let mut rig = Rig::new(4, 30).small_blocks(2);
    flood(&mut rig, 200);
    let snap = rig.s.history();
    while !step(&snap, 11, 1 << 20) {}
    while !step(&snap, 17, 1 << 20) {}
    let mut cache = BlockCache::new(DEFAULT_CACHE_BYTES);
    let reads0 = state_of_calls();
    let t = snap.sealed_rows(11, &mut cache).unwrap();
    assert!(t.exact);
    assert_eq!(
        state_of_calls() - reads0,
        0,
        "the index still holds width 11"
    );
}
