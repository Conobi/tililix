//! In-memory feed cost: 64 MB straight into `Term`, no PTY and no threads.
//! Separates the engine's own cost from our slicing, drains and locking,
//! and shows the scrollback page faults that dominate kernel time.
//!
//! Run: `cargo test --release -p tililix-term --test feed_speed -- --ignored --nocapture --test-threads=1`

mod perf_term;

use perf_term::{workloads, Usage};
use tililix_term::parse::{feed_locked, FeedScratch, FEED_SLICE};
use tililix_term::shared::TerminalShared;
use tililix_term::term::{Term, TermConfig};

/// The scrollback, in lines, used when a variant doesn't vary it.
const SCROLLBACK: usize = 1_000;

/// A fresh 24x80 terminal keeping `scrollback` lines.
fn new_term(scrollback: usize) -> Term {
    Term::new(TermConfig {
        scrollback_lines: scrollback,
        ..TermConfig::test(24, 80)
    })
    .expect("term")
}

/// One fresh terminal fed `bytes` by `feed`; the calling thread's usage meanwhile.
fn measure(bytes: &[u8], scrollback: usize, feed: impl FnOnce(&mut Term, &[u8])) -> Usage {
    let mut term = new_term(scrollback);
    let before = Usage::this_thread();
    feed(&mut term, bytes);
    Usage::this_thread().since(before)
}

#[test]
#[ignore = "measurement; run explicitly in release"]
fn feed_cost_by_slice_size_and_lock() {
    for (name, bytes) in workloads() {
        println!("{name}:");
        for slice in [bytes.len(), 256 << 10, FEED_SLICE, 4 << 10, 1 << 10] {
            let usage = measure(&bytes, SCROLLBACK, |t, b| {
                b.chunks(slice).for_each(|s| {
                    t.feed(s);
                })
            });
            println!("  {slice:>9} B slices: {usage}");
        }
        let drains = measure(&bytes, SCROLLBACK, |t, b| {
            let mut scratch = FeedScratch::default();
            for s in b.chunks(FEED_SLICE) {
                feed_locked(t, s, "host", &mut scratch);
                scratch.events.clear();
            }
        });
        println!("  parse-loop step (feed + drains): {drains}");
        // The real lock per slice, as the parse thread takes it.
        let shared = TerminalShared::new(new_term(SCROLLBACK));
        let mut scratch = FeedScratch::default();
        let before = Usage::this_thread();
        for s in bytes.chunks(FEED_SLICE) {
            let mut guard = shared.lock().expect("lock");
            feed_locked(&mut guard, s, "host", &mut scratch);
            scratch.events.clear();
            guard.release();
        }
        println!(
            "  parse-loop step + lock: {}",
            Usage::this_thread().since(before)
        );
    }
}

#[test]
#[ignore = "measurement; run explicitly in release"]
fn feed_cost_by_scrollback() {
    for (name, bytes) in workloads() {
        println!("{name}:");
        for scrollback in [0, 1_000, 10_000, 100_000] {
            let usage = measure(&bytes, scrollback, |t, b| {
                b.chunks(FEED_SLICE).for_each(|s| {
                    t.feed(s);
                })
            });
            println!("  scrollback {scrollback:>7} lines: {usage}");
        }
    }
}
