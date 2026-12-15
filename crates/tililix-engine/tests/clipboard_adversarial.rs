//! Hostile clipboard input: floods, memory bounds, odd text, and slicing independence.

mod clipboard_support;

use clipboard_support::{b64, commit, k5522, kitty_write, wdata, write_of, Rig};
use proptest::prelude::*;
use tililix_engine::clipboard::ClipboardLocation::Standard;
use tililix_engine::clipboard::ReadPolicy;
use tililix_engine::effects::REPLY_QUEUE_CAP;

#[test]
fn osc52_write_flood_coalesces() {
    let mut rig = Rig::new(true, ReadPolicy::Deny);
    rig.feed(&b"\x1b]52;c;aGk=\x07".repeat(10_000));
    let stats = *rig.effects.stats();
    assert_eq!(
        rig.take().writes,
        [write_of(Standard, "hi")],
        "no rate limit, one effect"
    );
    assert_eq!(stats.clipboard_writes_coalesced, 9_999);
    assert_eq!(stats.clipboard_writes_refused, 0);
}

#[test]
fn a_5522_read_flood_is_bounded_by_the_reply_queue() {
    let mut rig = Rig::new(true, ReadPolicy::Ask);
    rig.feed(&b"\x1b]5522;type=read\x1b\\".repeat(100_000));
    assert!(rig.queue.queued_bytes() <= REPLY_QUEUE_CAP);
    assert!(rig.queue.stats().replies_dropped > 0);
    assert!(rig.flushed().len() <= REPLY_QUEUE_CAP);
    assert!(rig.take().requests.is_empty());
}

#[test]
fn an_osc52_read_flood_keeps_eight_requests_and_a_bounded_queue() {
    let mut rig = Rig::new(true, ReadPolicy::Ask);
    rig.feed(&b"\x1b]52;c;?\x07".repeat(100_000));
    assert_eq!(rig.take().requests.len(), 8);
    assert_eq!(rig.table.outstanding().count(), 8);
    assert!(rig.queue.queued_bytes() <= REPLY_QUEUE_CAP);
}

#[test]
fn an_odd_id_flood_is_answered_in_bounded_memory_and_opens_nothing() {
    let mut rig = Rig::new(true, ReadPolicy::Deny);
    rig.feed(&b"\x1b]5522;type=write:id=a b\x1b\\".repeat(50_000));
    assert!(rig.queue.queued_bytes() <= REPLY_QUEUE_CAP);
    assert!(!rig.streams.has_transaction());
    assert_eq!(rig.streams.held_bytes(), 0);
}

#[test]
fn a_flood_of_data_packets_with_no_transaction_costs_nothing() {
    let mut rig = Rig::new(true, ReadPolicy::Deny);
    let packet = wdata("text/plain", "QUFB");
    rig.feed(&packet.repeat(100_000));
    assert!(rig.flushed().is_empty());
    assert_eq!(rig.streams.held_bytes(), 0);
}

#[test]
fn a_flood_of_new_transactions_never_holds_more_than_the_last() {
    let mut rig = Rig::new(true, ReadPolicy::Deny);
    for _ in 0..1_000 {
        rig.feed(&k5522("type=write:id=t", None));
        rig.feed(&wdata("text/plain", &b64(&[b'a'; 30_000])));
    }
    // The first spool allocation is 64 KiB by design; what matters is that it does not pile up.
    assert!(rig.streams.held_bytes() <= 64 * 1024 + 4_096 * 4);
}

#[test]
fn a_new_write_releases_the_spool_of_the_one_it_replaces() {
    let mib = 1024 * 1024;
    let mut rig = Rig::new(true, ReadPolicy::Deny);
    rig.feed(&k5522("type=write:id=old", None));
    for _ in 0..7 {
        rig.feed(&wdata("text/plain", &b64(&vec![b'a'; mib])));
    }
    rig.feed(&wdata("text/plain", &b64(&vec![b'a'; mib - 1_024])));
    let full = rig.streams.held_bytes();
    assert!(full >= 7 * mib, "the old spool grew to {full}");

    rig.feed(&k5522("type=write:id=new", None));
    rig.feed(&wdata("text/plain", &b64(&[b'b'; 1_000])));
    let after = rig.streams.held_bytes();
    assert!(
        after <= 64 * 1024,
        "the replaced spool must be released, {after} bytes still held"
    );
}

#[test]
fn osc5522_transaction_memory_is_capped_and_dropped_by_ris() {
    let mib = 1024 * 1024;
    let mut rig = Rig::new(true, ReadPolicy::Deny);
    rig.feed(&k5522("type=write:id=t", None));
    for _ in 0..8 {
        rig.feed(&wdata("text/plain", &b64(&vec![b'a'; mib])));
        assert!(
            rig.streams.held_bytes() <= 8 * mib + 64 * 1024,
            "{}",
            rig.streams.held_bytes()
        );
    }
    assert!(rig.flushed().is_empty(), "exactly 8 MiB is still accepted");
    rig.streams.reset();
    assert_eq!(rig.streams.held_bytes(), 0);
    assert!(!rig.streams.has_transaction());

    rig.feed(&k5522("type=write:id=t", None));
    for _ in 0..9 {
        rig.feed(&wdata("text/plain", &b64(&vec![b'a'; mib])));
    }
    assert_eq!(
        rig.flushed(),
        b"\x1b]5522;type=write:status=EFBIG:id=t\x1b\\"
    );
    assert_eq!(
        rig.streams.held_bytes(),
        0,
        "the failed transaction freed its spool"
    );
}

#[test]
fn an_interrupted_transaction_does_not_leak_into_the_next() {
    let mut rig = Rig::new(true, ReadPolicy::Deny);
    rig.feed(&k5522("type=write:id=a", None));
    rig.feed(&wdata("text/plain", &b64(b"stale")));
    rig.feed(&k5522("type=write:id=b", None));
    rig.feed(&wdata("text/plain", &b64(b"fresh")));
    rig.feed(&commit());
    assert_eq!(rig.take().writes, [write_of(Standard, "fresh")]);
    assert_eq!(
        rig.flushed(),
        b"\x1b]5522;type=write:status=DONE:id=b\x1b\\"
    );
}

#[test]
fn bidirectional_and_format_characters_are_kept_byte_for_byte() {
    let text = "a\u{202E}b\u{200B}c\u{FEFF}d\u{2066}e\u{7}f\u{1b}g\u{0}h";
    let mut rig = Rig::new(true, ReadPolicy::Deny);
    rig.feed(&clipboard_support::osc52("c", &b64(text.as_bytes())));
    assert_eq!(rig.take().writes, [write_of(Standard, text)]);
    rig.feed(&kitty_write("text/plain", text.as_bytes()));
    assert_eq!(rig.take().writes, [write_of(Standard, text)]);
    rig.flushed();
}

#[test]
fn an_escape_inside_a_string_cuts_it_and_leaves_no_write() {
    let mut rig = Rig::new(true, ReadPolicy::Deny);
    rig.feed(b"\x1b]52;c;aGVs\x1b[0m");
    rig.feed(b"\x1b]52;c;aGVs\x18bG8=\x07");
    assert!(
        rig.take().writes.is_empty(),
        "a cut string is never applied"
    );
    rig.feed(&clipboard_support::osc52("c", "aGk="));
    assert_eq!(rig.take().writes, [write_of(Standard, "hi")]);
}

fn corpus() -> Vec<Vec<u8>> {
    let mut all = vec![
        b"\x1b]52;c;aGVsbG8=\x07".to_vec(),
        b"\x1b]52;;?\x1b\\".to_vec(),
        b"\x1b]1337;Copy=:aGk=\x07".to_vec(),
        b"\x1b]5522;type=read:id=r;ignored\x1b\\".to_vec(),
        b"\x1b]5522;type=write:id=a b\x1b\\".to_vec(),
        b"\x1b]5522;type=wdata:mime=@@@@;aGk=\x1b\\".to_vec(),
        b"\x1b]52;c;@@@@\x07".to_vec(),
    ];
    all.push(kitty_write("text/plain", b"split me anywhere"));
    all.push(
        [
            k5522("type=write", None),
            wdata("text/html", "PGI+"),
            clipboard_support::k5522(
                &format!("type=walias:mime={}", b64(b"text/html")),
                Some(&b64(b"text/plain STRING")),
            ),
            commit(),
        ]
        .concat(),
    );
    all
}

proptest! {
    #[test]
    fn results_do_not_depend_on_feed_boundaries(
        pick in proptest::collection::vec(0..9_usize, 1..6),
        cuts in proptest::collection::vec(1..40_usize, 1..8),
    ) {
        let corpus = corpus();
        let input: Vec<u8> = pick.iter().flat_map(|i| corpus[*i % corpus.len()].clone()).collect();
        let run = |chunks: &[usize]| {
            let mut rig = Rig::new(true, ReadPolicy::Ask);
            let mut rest = &input[..];
            for n in chunks.iter().cycle() {
                if rest.is_empty() {
                    break;
                }
                let (head, tail) = rest.split_at((*n).min(rest.len()));
                rig.feed(head);
                rest = tail;
            }
            let drained = rig.take();
            (drained.writes, drained.requests.len(), rig.flushed())
        };
        prop_assert_eq!(run(&cuts), run(&[usize::MAX]));
    }
}
