//! Raw sealed blocks: ledger, compression order, raw cap, accounting.

mod batch_support;
use batch_support::*;
use tililix_engine::storage::{BlockCodec, CodecError, FreezeLimits};
use tililix_engine::sync::Arc;

fn raw_limits() -> FreezeLimits {
    FreezeLimits {
        compress_at_seal: false,
        seal_lines: 4,
        batch_rows: 1,
        max_staged_bytes: 0,
        ..FreezeLimits::default()
    }
}

fn flood(s: &mut tililix_engine::storage::Screen, t: &tililix_engine::storage::Tables, n: usize) {
    for i in 0..n {
        put(s, 0, &format!("line number {i:06} {}", "x".repeat(40)));
        scroll(s, t, 1);
    }
}

#[test]
fn blocks_seal_raw_and_compress_oldest_first() {
    let (mut s, t) = world(3, 80);
    s.frozen_mut().set_limits(raw_limits());
    flood(&mut s, &t, 40);
    let raw = s.frozen().blocks().filter(|b| !b.is_packed()).count();
    assert!(raw >= 8 && s.frozen().raw_pending_bytes() > 0);
    let r = s.frozen_mut().compress_raw(0, None);
    assert_eq!(r.blocks, 1, "a budget of zero still compresses one block");
    let packed: Vec<bool> = s.frozen().blocks().map(|b| b.is_packed()).collect();
    assert_eq!(
        packed.iter().position(|p| !p),
        Some(1),
        "the oldest went first: {packed:?}"
    );
    assert_eq!(lines(&s).len(), 40, "reads are unchanged");
    assert!(s.frozen().check().is_ok());
}

#[test]
fn the_raw_cap_compresses_inline_in_a_long_flood() {
    let (mut s, t) = world(3, 80);
    s.frozen_mut().set_limits(FreezeLimits {
        max_raw_sealed_bytes: 2_000,
        ..raw_limits()
    });
    flood(&mut s, &t, 600);
    assert!(
        s.frozen().raw_pending_bytes() <= 2_000 + 4 * 130,
        "raw bytes settle at the cap plus one block: {}",
        s.frozen().raw_pending_bytes()
    );
    assert!(s.frozen().blocks().any(|b| b.is_packed()));
    assert!(s.frozen().check().is_ok());
}

/// A codec that cannot shrink anything.
struct NoGain;
impl BlockCodec for NoGain {
    fn compress(&self, _raw: &[u8], _out: &mut Vec<u8>) {}
    fn decompress(&self, _i: &[u8], _n: usize, _o: &mut Vec<u8>) -> Result<(), CodecError> {
        Err(CodecError::Corrupt)
    }
}

#[test]
fn an_incompressible_block_leaves_the_ledger_after_one_try() {
    let (mut s, t) = world(3, 80);
    s.frozen_mut().set_codec(Arc::new(NoGain));
    s.frozen_mut().set_limits(raw_limits());
    flood(&mut s, &t, 20);
    let first = s.frozen_mut().compress_raw(usize::MAX, None);
    assert!(
        first.blocks == 0 && first.bytes > 0,
        "tried, gained nothing"
    );
    assert_eq!(s.frozen().raw_pending_bytes(), 0);
    let again = s.frozen_mut().compress_raw(usize::MAX, None);
    assert_eq!(again.bytes, 0, "never retried");
}

#[test]
fn prune_retreat_and_clear_keep_the_ledger_exact() {
    let (mut s, t) = world(3, 80);
    s.frozen_mut().set_limits(raw_limits());
    flood(&mut s, &t, 60);
    s.settle(&t);
    let from = s.frozen().first_line().saturating_add(30);
    let _ = s.truncate_tail(from, false);
    assert!(
        s.frozen().check().is_ok(),
        "ledger matches the raw blocks after a truncate"
    );
    s.erase_scrollback();
    assert_eq!(s.frozen().raw_pending_bytes(), 0);
    assert!(s.frozen().check().is_ok());
}

#[test]
fn compressing_under_a_held_snapshot_counts_the_raw_block_it_holds() {
    let (mut s, t) = world(3, 80);
    s.frozen_mut().set_limits(raw_limits());
    flood(&mut s, &t, 40);
    let snap = s.history();
    let before: Vec<_> = (s.frozen().first_line().get()..snap.sealed_end().get())
        .map(|r| {
            snap.line(
                tililix_engine::storage::LineId::ORIGIN
                    .saturating_add(r - tililix_engine::storage::LineId::ORIGIN.get()),
            )
            .unwrap()
            .unwrap()
        })
        .collect();
    let _ = s.frozen_mut().compress_raw(usize::MAX, None);
    assert!(
        s.snapshot_held_bytes() > 0,
        "the replaced raw blocks are held by the snapshot"
    );
    let after = snap.line(before[0].id).unwrap().unwrap();
    assert_eq!(after, before[0], "the snapshot reads the same text");
    drop(snap);
    s.trim_snapshots();
    assert_eq!(s.snapshot_held_bytes(), 0);
}

/// A bulk flush of the stage (settle) may leave raw sealed bytes over the cap by at most what the
/// stage held; one more compression pass brings them back under it.
#[test]
fn a_bulk_stage_flush_overshoots_the_raw_cap_by_at_most_the_stage() {
    let cap = 20_000_u64;
    let stage = 1 << 20;
    let (mut s, t) = world(3, 80);
    s.frozen_mut().set_limits(FreezeLimits {
        max_raw_sealed_bytes: usize::try_from(cap).unwrap(),
        max_staged_bytes: stage,
        compress_at_seal: false,
        seal_lines: 64,
        batch_rows: 1,
        ..FreezeLimits::default()
    });
    flood(&mut s, &t, 6_000);
    s.settle(&t);
    let raw = s.frozen().raw_pending_bytes();
    assert!(
        raw <= cap + u64::try_from(stage).unwrap(),
        "raw {raw} within the cap plus the stage"
    );
    let _ = s.frozen_mut().compress_raw(usize::MAX, Some(cap));
    assert!(s.frozen().raw_pending_bytes() <= cap + 64 * 130);
    assert_eq!(lines(&s).len(), 6_000, "no line lost");
    assert!(s.frozen().check().is_ok());
}
