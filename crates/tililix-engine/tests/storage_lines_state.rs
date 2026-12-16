//! Cost counters and state of the line reads.

mod history_support;
mod reader_support;
use reader_support::*;

/// Catches: `Frozen::line` decoding the whole block on every call: 8 lines of one block cost
/// one decode, not eight.
#[test]
fn frozen_line_decodes_a_block_once_for_its_lines() {
    let mut rig = Rig::new(4, 20).small_blocks(8);
    rig.lines(120, "f");
    rig.s.settle(&rig.t);
    let first = rig.s.frozen().first_line().get();
    let before = rig.s.stats().blocks_decoded;
    for raw in first..first + 8 {
        rig.s.frozen().line(id_at(raw)).unwrap().unwrap();
    }
    let after = rig.s.stats().blocks_decoded;
    assert_eq!(after - before, 1);
}

#[test]
fn a_snapshot_line_read_uses_its_own_cache() {
    let mut rig = Rig::new(4, 20).small_blocks(8);
    rig.lines(120, "g");
    rig.s.settle(&rig.t);
    let snap = rig.s.history();
    for raw in snap.first_line().get()..snap.first_line().get() + 8 {
        snap.line(id_at(raw)).unwrap().unwrap();
    }
    assert_eq!(snap.cache_stats().decodes, 1);
}

#[test]
fn a_revoked_snapshot_drops_its_cache() {
    let mut rig = Rig::new(4, 20).small_blocks(8);
    rig.lines(60, "h");
    rig.s.settle(&rig.t);
    let snap = rig.s.history();
    snap.line(snap.first_line()).unwrap().unwrap();
    rig.s.erase_scrollback();
    assert!(snap.line(snap.first_line()).is_err());
    assert_eq!(snap.cache_stats().bytes, 0);
}
