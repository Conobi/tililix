//! `QueueHost`: a read is a request and a held slot, or an already-empty slot in order.

use tililix_engine::clipboard::{ClipboardHost, ClipboardLocation, QueueHost, ReadOutcome};
use tililix_engine::effects::{
    DrainBudget, Effect, Effects, Reply, ReplyQueue, Request, RequestTable, Resolution, Terminator,
    DEFAULT_MAX_READS, REPLY_QUEUE_CAP,
};

fn parts() -> (Effects, ReplyQueue, RequestTable) {
    (
        Effects::new(DrainBudget::DEFAULT),
        ReplyQueue::new(REPLY_QUEUE_CAP),
        RequestTable::new(DEFAULT_MAX_READS),
    )
}

fn flushed(queue: &mut ReplyQueue) -> Vec<u8> {
    let bytes: Vec<u8> = queue.readable().flatten().copied().collect();
    queue.consume(bytes.len());
    bytes
}

#[test]
fn an_allowed_read_becomes_a_request_and_a_held_slot() {
    let (mut fx, mut queue, mut table) = parts();
    let outcome = QueueHost {
        effects: &mut fx,
        queue: &mut queue,
        table: &mut table,
    }
    .read(ClipboardLocation::Primary, Terminator::St, true);
    assert_eq!(outcome, ReadOutcome::Asked);
    let effects: Vec<Effect> = fx.drain().collect();
    assert!(
        matches!(
            effects.as_slice(),
            [Effect::Request(
                _,
                Request::ClipboardRead {
                    location: ClipboardLocation::Primary,
                    terminator: Terminator::St
                }
            )]
        ),
        "{effects:?}"
    );
    assert_eq!(queue.len(), 1);
    assert!(flushed(&mut queue).is_empty(), "held until answered");
    assert_eq!(table.outstanding().count(), 1);
}

#[test]
fn a_refused_read_is_an_empty_slot_in_order() {
    let (mut fx, mut queue, mut table) = parts();
    let mut host = QueueHost {
        effects: &mut fx,
        queue: &mut queue,
        table: &mut table,
    };
    host.reply(Reply::Da2 { firmware: 0 });
    let outcome = host.read(ClipboardLocation::Standard, Terminator::Bel, false);
    host.reply(Reply::OperatingStatusOk);
    assert_eq!(outcome, ReadOutcome::Refused);
    assert!(fx.is_empty(), "no request for a refused read");
    assert_eq!(table.outstanding().count(), 0);
    assert_eq!(
        flushed(&mut queue),
        b"\x1b[>1;0;0c\x1b]52;c;\x07\x1b[0n",
        "the empty answer sits between the two replies"
    );
}

#[test]
fn the_ninth_unresolved_read_is_answered_empty() {
    let (mut fx, mut queue, mut table) = parts();
    let mut outcomes = Vec::new();
    for _ in 0..10 {
        outcomes.push(
            QueueHost {
                effects: &mut fx,
                queue: &mut queue,
                table: &mut table,
            }
            .read(ClipboardLocation::Standard, Terminator::Bel, true),
        );
    }
    let asked = outcomes
        .iter()
        .filter(|o| **o == ReadOutcome::Asked)
        .count();
    assert_eq!(asked, 8);
    assert_eq!(fx.drain().count(), 8);
    assert_eq!(queue.len(), 10);
    for id in table.outstanding().collect::<Vec<_>>() {
        let taken = table.take(id).expect("outstanding");
        assert!(queue.resolve(taken.slot, Resolution::Empty));
    }
    assert_eq!(flushed(&mut queue), b"\x1b]52;c;\x07".repeat(10));
}

#[test]
fn a_write_reaches_the_effects_and_a_full_queue_drops_replies_without_failing() {
    let (mut fx, mut queue, mut table) = parts();
    let mut host = QueueHost {
        effects: &mut fx,
        queue: &mut queue,
        table: &mut table,
    };
    host.write(tililix_engine::clipboard::ClipboardWrite {
        location: ClipboardLocation::Selection,
        text: Some("x".to_owned()),
    });
    for _ in 0..100_000 {
        host.reply(Reply::OperatingStatusOk);
    }
    assert!(queue.queued_bytes() <= REPLY_QUEUE_CAP);
    assert!(queue.stats().replies_dropped > 0);
    let effects: Vec<Effect> = fx.drain().collect();
    assert!(matches!(effects.as_slice(), [Effect::ClipboardWrite(_)]));
}
