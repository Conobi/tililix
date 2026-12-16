//! The decoded-block cache: bounded, LRU, keyed by block identity.

mod history_support;
mod reader_support;
use reader_support::*;
use tililix_engine::storage::{BlockCache, DEFAULT_CACHE_BYTES, MIN_CACHE_BYTES};

#[test]
fn a_cache_never_holds_more_than_its_budget() {
    // 600 lines of 3000 characters: about 1.8 MB of text in blocks of four lines, so a 1 MiB cache must evict.
    let mut rig = Rig::new(4, 200).small_blocks(4);
    for _ in 0..600 {
        rig.line(&"c".repeat(3000));
    }
    rig.s.settle(&rig.t);
    let snap = rig.s.history();
    let mut cache = BlockCache::new(MIN_CACHE_BYTES);
    for raw in snap.first_line().get()..snap.sealed_end().get() {
        snap.line_cached(id_at(raw), &mut cache).unwrap().unwrap();
        assert!(cache.bytes() <= MIN_CACHE_BYTES);
    }
    assert!(cache.hits() > 0 && cache.decodes() > 0);
    assert!(cache.evictions() > 0, "the budget really bound");
}

#[test]
fn a_budget_below_the_floor_is_raised_to_it() {
    assert_eq!(BlockCache::new(1).budget(), MIN_CACHE_BYTES);
    assert_eq!(
        BlockCache::new(DEFAULT_CACHE_BYTES).budget(),
        DEFAULT_CACHE_BYTES
    );
}

/// Catches: a scan that decodes the block again for every line it reads (the quadratic pull):
/// a sequential read of N lines decodes each block once.
#[test]
fn a_sequential_read_decodes_each_block_once() {
    let mut rig = Rig::new(4, 20).small_blocks(8);
    rig.lines(200, "q");
    rig.s.settle(&rig.t);
    let snap = rig.s.history();
    let mut cache = BlockCache::new(DEFAULT_CACHE_BYTES);
    let n = snap.sealed_end().get() - snap.first_line().get();
    for raw in snap.first_line().get()..snap.sealed_end().get() {
        snap.line_cached(id_at(raw), &mut cache).unwrap().unwrap();
    }
    assert_eq!(cache.decodes(), n.div_ceil(8));
    assert_eq!(cache.hits(), n - n.div_ceil(8));
}

#[test]
fn a_block_larger_than_half_the_budget_is_read_through_and_not_kept() {
    let mut rig = Rig::new(4, 20).small_blocks(2);
    rig.line(&"x".repeat(900_000));
    rig.lines(6, "t");
    rig.s.settle(&rig.t);
    let snap = rig.s.history();
    let mut cache = BlockCache::new(MIN_CACHE_BYTES);
    snap.line_cached(snap.first_line(), &mut cache)
        .unwrap()
        .unwrap();
    assert_eq!(cache.bytes(), 0);
    assert_eq!(cache.transient(), 1);
}

/// Catches: a cache keyed by block address serving a freed block's text for a new block at the
/// same address (the entry holds an `Arc`, so the address stays taken while cached).
#[test]
fn a_cache_never_serves_a_cleared_stores_text_for_the_new_store() {
    let mut rig = Rig::new(4, 20).small_blocks(4);
    rig.lines(40, "p");
    rig.s.settle(&rig.t);
    let snap = rig.s.history();
    let mut cache = BlockCache::new(DEFAULT_CACHE_BYTES);
    let old = snap
        .line_cached(snap.first_line(), &mut cache)
        .unwrap()
        .unwrap()
        .text;
    assert!(old.starts_with('p'));
    rig.s.reset(); // the store's blocks are dropped; the old snapshot is revoked
    rig.lines(40, "r");
    rig.s.settle(&rig.t);
    let fresh = rig.s.history();
    let first = fresh.first_line();
    let got = fresh.line_cached(first, &mut cache).unwrap().unwrap();
    let truth = rig.s.frozen().line(first).unwrap().unwrap();
    assert_eq!(got.text, truth.text);
    // `reset` leaves the rig's cursor mid-screen, so the first line may be blank; no line of
    // the old store may show through the cache.
    for raw in first.get()..fresh.sealed_end().get() {
        let l = fresh.line_cached(id_at(raw), &mut cache).unwrap().unwrap();
        assert!(l.text.is_empty() || l.text.starts_with('r'), "{:?}", l.text);
    }
}
