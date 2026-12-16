//! Peak allocation of the readers: a 10 MiB read and a snapshot's own cache.

mod history_support;
mod reader_support;
use history_support::Rig;
use reader_support::*;
use tililix_engine::storage::{BlockCache, LineResume, Pos, ReadLimits, MIN_CACHE_BYTES};

#[global_allocator]
static ALLOC: dhat::Alloc = dhat::Alloc;

fn big_rig() -> Rig {
    let mut r = Rig::new(24, 80).small_blocks(256);
    r.lines(
        120_000,
        "some terminal output that is about a hundred bytes long, give or take a few bytes, ok",
    );
    r.s.settle(&r.t);
    r
}

/// Catches: a read that copies every block's decoded text next to the output, or that grows
/// the output by doubling (the peak would be twice what the caller asked for).
fn read_lines_of_ten_mib_of_history_allocates_about_what_it_returns() {
    let mut rig = big_rig();
    let snap = rig.s.history();
    let first = Pos {
        line: snap.first_line(),
        off: 0,
    };
    let _p = dhat::Profiler::builder().testing().build();
    let mut out = String::with_capacity(11 << 20);
    let cap = out.capacity();
    let mut cache = BlockCache::new(MIN_CACHE_BYTES);
    let lim = ReadLimits {
        max_lines: usize::MAX,
        max_bytes: 10 << 20,
        max_blocks_decoded: usize::MAX,
    };
    let r = snap
        .read_lines(first, &lim, LineResume::default(), &mut cache, &mut out)
        .unwrap();
    let stats = dhat::HeapStats::get();
    assert!(out.len() > 9 << 20, "read {} bytes", out.len());
    assert_eq!(out.capacity(), cap, "no reallocation of the output");
    assert!(
        stats.max_bytes < cap + (4 << 20),
        "peak {} for {} bytes read",
        stats.max_bytes,
        r.bytes
    );
}

/// Catches: a snapshot cache that ignores its budget while `line` walks the whole history.
fn a_snapshot_cache_stays_under_its_budget() {
    let mut rig = big_rig();
    let snap = rig.s.history();
    let _p = dhat::Profiler::builder().testing().build();
    for raw in snap.first_line().get()..snap.sealed_end().get() {
        let _ = snap.line(id_at(raw)).unwrap().unwrap();
    }
    let peak = dhat::HeapStats::get().max_bytes;
    assert!(
        peak < 3 << 20,
        "peak {peak} bytes: 1 MiB cache, one line, one decoded block of slack"
    );
}

/// Runs on the main thread: nothing else in the process allocates while dhat counts.
fn main() {
    read_lines_of_ten_mib_of_history_allocates_about_what_it_returns();
    a_snapshot_cache_stays_under_its_budget();
}
