//! `HistoryFeed`: sealed lines in order, joined across pieces, cut at a cap, one block per step.

mod search_support;

use search_support::ERig;
use tililix_engine::readers::search::{FeedEvent, FeedLimits, FeedStep, HistoryFeed, Restart};
use tililix_engine::storage::{BlockCache, DEFAULT_CACHE_BYTES};

type Got = Vec<(u64, String, bool)>;

fn cache() -> BlockCache {
    BlockCache::new(DEFAULT_CACHE_BYTES)
}

/// Runs the feed to `Done`, taking a fresh snapshot each step.
fn collect(feed: &mut HistoryFeed, v: &mut ERig, cache: &mut BlockCache) -> Got {
    let mut out = Vec::new();
    for _ in 0..1_000_000 {
        let hs = v.engine.history_snapshot();
        let step = feed.step(&hs, cache, &mut |e| {
            if let FeedEvent::Line { id, bytes, cut } = e {
                out.push((id.get(), String::from_utf8_lossy(bytes).into_owned(), cut));
            }
        });
        match step {
            FeedStep::More => continue,
            FeedStep::Done => return out,
            FeedStep::Restart(r) => panic!("restart {r:?}"),
        }
    }
    panic!("the feed never ended");
}

fn new_feed(v: &mut ERig, limits: FeedLimits) -> HistoryFeed {
    let (epoch, seen) = v.epoch();
    let first = v.engine.history_snapshot().first_line();
    HistoryFeed::new(epoch, seen, first, limits)
}

#[test]
fn the_feed_returns_every_sealed_line_once_in_order() {
    let mut v = ERig::numbered_lines(24, 80, 3_000);
    let first = v.engine.history_snapshot().first_line();
    let mut feed = new_feed(
        &mut v,
        FeedLimits {
            step_lines: 7,
            ..FeedLimits::DEFAULT
        },
    );
    let got = collect(&mut feed, &mut v, &mut cache());
    let sealed = v.engine.history_snapshot().sealed_end().get() - first.get();
    assert_eq!(got.len() as u64, sealed, "every sealed line, once");
    for (i, (id, text, cut)) in got.iter().enumerate() {
        assert_eq!(*id, first.get() + i as u64, "ids consecutive");
        assert_eq!(text, &format!("line {i:03}"));
        assert!(!cut);
    }
    assert_eq!(feed.lines_fed(), sealed);
}

#[test]
fn a_clear_between_the_read_and_the_sink_call_delivers_nothing() {
    let mut v = ERig::numbered_lines(24, 80, 3_000);
    let mut feed = new_feed(&mut v, FeedLimits::DEFAULT);
    let mut c = cache();
    let hs = v.engine.history_snapshot();
    let mut delivered = 0_usize;
    let step = feed.step(&hs, &mut c, &mut |_| {
        delivered += 1;
        if delivered == 1 {
            v.feed(b"\x1b[3J");
        }
    });
    assert_eq!(step, FeedStep::Restart(Restart::Cleared));
    assert_eq!(
        delivered, 1,
        "the event being delivered when the clear came, never a second"
    );
    let mut after = 0;
    let hs2 = v.engine.history_snapshot();
    let again = feed.step(&hs2, &mut c, &mut |_| after += 1);
    assert_eq!(again, FeedStep::Restart(Restart::Cleared));
    assert_eq!(
        after, 0,
        "nothing of the erased history is delivered afterwards"
    );
}

#[test]
fn an_oversized_line_is_cut_and_flagged_and_the_rest_discarded() {
    let mut v = ERig::repeated_lines(24, 80, 1, &"x".repeat(1_000));
    v.push_lines(3_000);
    v.settle();
    let limits = FeedLimits {
        line_cap: 64,
        ..FeedLimits::DEFAULT
    };
    let mut feed = new_feed(&mut v, limits);
    let got = collect(&mut feed, &mut v, &mut cache());
    assert_eq!(got[0].1.len(), 64);
    assert!(got[0].2, "flagged as cut");
    assert!(!got[1].2, "the next line is whole");
}

#[test]
fn each_step_decodes_at_most_one_block() {
    let mut v = ERig::numbered_lines(24, 80, 3_000);
    let mut feed = new_feed(&mut v, FeedLimits::DEFAULT);
    let mut c = cache();
    let mut steps = 0;
    loop {
        let before = c.decodes();
        let hs = v.engine.history_snapshot();
        let step = feed.step(&hs, &mut c, &mut |_| {});
        assert!(
            c.decodes() - before <= 1,
            "step {steps} decoded more than a block"
        );
        steps += 1;
        if step == FeedStep::Done {
            break;
        }
        assert_eq!(step, FeedStep::More);
    }
    assert!(steps > 3);
}

#[test]
fn a_line_that_continues_is_one_event_without_a_newline() {
    let mut v = ERig::repeated_lines(24, 80, 1, &"0123456789".repeat(260_000));
    v.push_lines(40);
    v.settle();
    let mut feed = new_feed(&mut v, FeedLimits::DEFAULT);
    let got = collect(&mut feed, &mut v, &mut cache());
    assert_eq!(got[0].1.len(), 2_600_000, "the pieces are joined");
    assert!(!got[0].1.contains('\n'));
    assert_eq!(
        got[1].1, "line 000",
        "the line after takes the id after the last piece"
    );
    assert_eq!(got[1].0, got[0].0 + 3, "three pieces under one id");
}

#[test]
fn a_prune_reports_pruned_with_the_new_first_line() {
    let mut v = ERig::numbered_lines(24, 80, 400);
    let mut feed = new_feed(&mut v, FeedLimits::DEFAULT);
    v.budget_lines(50);
    v.push_lines(300);
    v.settle();
    let hs = v.engine.history_snapshot();
    let step = feed.step(&hs, &mut cache(), &mut |_| {});
    assert_eq!(step, FeedStep::Restart(Restart::Pruned));
    assert_eq!(feed.next_line(), hs.first_line());
}

#[test]
fn a_step_never_exceeds_its_line_limit() {
    let mut v = ERig::numbered_lines(24, 80, 3_000);
    let limits = FeedLimits {
        step_lines: 7,
        step_bytes: 1 << 10,
        ..FeedLimits::DEFAULT
    };
    let mut feed = new_feed(&mut v, limits);
    let mut c = cache();
    loop {
        let mut n = 0;
        let hs = v.engine.history_snapshot();
        let step = feed.step(&hs, &mut c, &mut |_| n += 1);
        assert!(n <= 7, "{n} events in one step");
        if step == FeedStep::Done {
            break;
        }
    }
}

#[test]
fn feeding_resumes_across_snapshots() {
    let mut v = ERig::numbered_lines(24, 80, 500);
    let mut feed = new_feed(
        &mut v,
        FeedLimits {
            step_lines: 16,
            ..FeedLimits::DEFAULT
        },
    );
    let mut c = cache();
    let mut ids: Vec<u64> = Vec::new();
    for round in 0..4 {
        for _ in 0..100_000 {
            let hs = v.engine.history_snapshot();
            let step = feed.step(&hs, &mut c, &mut |e| {
                if let FeedEvent::Line { id, .. } = e {
                    ids.push(id.get());
                }
            });
            if step == FeedStep::Done {
                break;
            }
            assert_eq!(step, FeedStep::More);
        }
        v.push_lines(100 + round);
        v.settle();
    }
    assert!(
        ids.windows(2).all(|w| w[1] == w[0] + 1),
        "none twice, none lost"
    );
}

#[test]
fn search_feed_does_not_grow_resident_bytes_beyond_the_cache_budget() {
    let mut v = ERig::numbered_lines(24, 80, 20_000);
    let mut feed = new_feed(&mut v, FeedLimits::DEFAULT);
    let mut c = BlockCache::new(256 << 10);
    let mut peak = 0;
    loop {
        let hs = v.engine.history_snapshot();
        let step = feed.step(&hs, &mut c, &mut |_| {});
        peak = peak.max(c.bytes());
        if step == FeedStep::Done {
            break;
        }
    }
    assert!(
        peak <= c.budget().max(256 << 10) * 2,
        "cache peaked at {peak}"
    );
}

#[test]
fn a_corrupt_block_is_skipped_as_a_range_and_the_feed_goes_on() {
    let mut v = ERig::numbered_lines(24, 80, 200);
    v.corrupt_block(1);
    let first = v.first_line();
    let mut feed = new_feed(&mut v, FeedLimits::DEFAULT);
    let (mut lines, mut skipped) = (Vec::new(), Vec::new());
    let mut c = cache();
    loop {
        let hs = v.engine.history_snapshot();
        let step = feed.step(&hs, &mut c, &mut |e| match e {
            FeedEvent::Line { id, .. } => lines.push(id.get()),
            FeedEvent::Skipped { first, end } => skipped.push((first.get(), end.get())),
        });
        match step {
            FeedStep::More => {}
            FeedStep::Done => break,
            FeedStep::Restart(r) => panic!("restart {r:?}"),
        }
    }
    assert!(!skipped.is_empty(), "the bad block is reported");
    let (s0, s1) = skipped[0];
    assert!(
        s0 >= first.get() + 8 && s1 <= first.get() + 16 + 8,
        "the range names block 1: {skipped:?}"
    );
    assert!(
        lines.contains(&first.get()),
        "lines before it are delivered"
    );
    assert!(
        lines.iter().any(|&l| l >= first.get() + 16),
        "and lines after it"
    );
    assert!(
        lines.iter().all(|&l| l < s0 || l >= s1),
        "no line is delivered from the bad range"
    );
}

#[test]
fn a_revoked_snapshot_asks_for_a_restart() {
    let mut v = ERig::numbered_lines(24, 80, 400);
    let mut feed = new_feed(&mut v, FeedLimits::DEFAULT);
    let hs = v.engine.history_snapshot();
    // A cap of zero revokes any snapshot that keeps pruned blocks alive.
    v.engine
        .screens_mut()
        .get_mut(tililix_engine::storage::ScreenKey::Primary)
        .set_max_snapshot_held_bytes(0);
    v.budget_lines(50);
    v.push_lines(300);
    v.settle();
    assert!(
        hs.is_stale(),
        "the held-memory cap revoked the old snapshot"
    );
    let step = feed.step(&hs, &mut cache(), &mut |_| {
        panic!("nothing is delivered from a revoked snapshot")
    });
    assert_eq!(step, FeedStep::Restart(Restart::Revoked));
    // a fresh snapshot works again
    let hs2 = v.engine.history_snapshot();
    assert!(!hs2.is_stale());
}

#[test]
fn lines_before_a_corrupt_block_are_delivered_even_with_small_steps() {
    let mut v = ERig::numbered_lines(24, 80, 200);
    let first = v.first_line();
    // a first step (small, so it leaves block 0 cached and unfinished) then the corruption
    let mut feed = new_feed(
        &mut v,
        FeedLimits {
            step_lines: 3,
            ..FeedLimits::DEFAULT
        },
    );
    let mut c = cache();
    let mut events: Vec<(bool, u64)> = Vec::new(); // (is a skip, first id)
    let mut one = |v: &mut ERig, feed: &mut HistoryFeed, c: &mut BlockCache| {
        let hs = v.engine.history_snapshot();
        feed.step(&hs, c, &mut |e| match e {
            FeedEvent::Line { id, .. } => events.push((false, id.get())),
            FeedEvent::Skipped { first, .. } => events.push((true, first.get())),
        })
    };
    assert_eq!(one(&mut v, &mut feed, &mut c), FeedStep::More);
    v.corrupt_block(1);
    for _ in 0..10_000 {
        match one(&mut v, &mut feed, &mut c) {
            FeedStep::More => {}
            FeedStep::Done => break,
            FeedStep::Restart(r) => panic!("restart {r:?}"),
        }
    }
    let skip_at = events
        .iter()
        .position(|e| e.0)
        .expect("the bad block is reported");
    let before: Vec<u64> = events[..skip_at].iter().map(|e| e.1).collect();
    let want: Vec<u64> = (first.get()..first.get() + 8).collect();
    assert_eq!(
        before, want,
        "every line of block 0 comes before the skip, none lost"
    );
}
