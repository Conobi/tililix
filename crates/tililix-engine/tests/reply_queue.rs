//! The reply queue through its own API: no engine, no parser.

use std::num::NonZeroU32;

use tililix_engine::effects::{
    account, drain_reset, ClipboardContents, ClipboardLocation, Dropped, EmptyAnswer, HostText,
    KittyMessage, KittyResponse, Reply, ReplyQueue, RequestId, Resolution, Terminator,
    KITTY_REPLY_MAX, READ_MAX_BYTES, REPLY_QUEUE_CAP, SLOT_OVERHEAD,
};

const STATUS: &[u8] = b"\x1b[0n";
const STATUS_COST: usize = 4 + SLOT_OVERHEAD;

fn clip(terminator: Terminator) -> EmptyAnswer {
    EmptyAnswer::ClipboardRead {
        location: ClipboardLocation::Standard,
        terminator,
    }
}

fn drain_all(q: &mut ReplyQueue) -> Vec<u8> {
    let all: Vec<u8> = q.readable().flatten().copied().collect();
    q.consume(all.len());
    all
}

fn cpr(row: u16) -> Reply<'static> {
    Reply::CursorPosition { row, col: 1 }
}

#[test]
fn accounting_is_exact_over_a_small_domain() {
    for cap in 0..=8_usize {
        for bytes in 0..=cap {
            for cost in 0..=10_usize {
                for dropping in [false, true] {
                    let a = account(bytes, cap, cost, dropping);
                    assert!(a.bytes <= cap);
                    if dropping {
                        assert!(!a.accepted && a.dropping && a.bytes == bytes);
                    } else if bytes + cost <= cap {
                        assert!(a.accepted && !a.dropping && a.bytes == bytes + cost);
                    } else {
                        assert!(!a.accepted && a.dropping && a.bytes == bytes);
                    }
                }
            }
        }
    }
    assert!(!account(usize::MAX, usize::MAX, 1, false).accepted);
}

#[test]
fn dropping_clears_only_when_nothing_is_left() {
    assert!(drain_reset(1, 0, true));
    assert!(drain_reset(0, 1, true));
    assert!(!drain_reset(0, 0, true));
    assert!(!drain_reset(5, 5, false));
}

#[test]
fn replies_leave_in_order_and_consume_drains() {
    let mut q = ReplyQueue::new(REPLY_QUEUE_CAP);
    for row in 1..=3 {
        q.push_reply(cpr(row)).expect("fits");
    }
    assert_eq!(
        q.readable().collect::<Vec<_>>(),
        [&b"\x1b[1;1R"[..], b"\x1b[2;1R", b"\x1b[3;1R"]
    );
    q.consume(5);
    assert_eq!(q.readable().next(), Some(&b"\x1b[1;1R"[5..]));
    assert_eq!(drain_all(&mut q), b"R\x1b[2;1R\x1b[3;1R");
    assert!(q.is_empty());
    assert_eq!(q.queued_bytes(), 0);
}

#[test]
fn reply_queue_capped_at_256_kib() {
    let mut q = ReplyQueue::new(REPLY_QUEUE_CAP);
    let mut kept = 0_usize;
    for _ in 0..100_000 {
        if q.push_reply(Reply::OperatingStatusOk).is_ok() {
            kept += 1;
        }
    }
    assert!(q.queued_bytes() <= REPLY_QUEUE_CAP);
    assert_eq!(kept, REPLY_QUEUE_CAP / STATUS_COST);
    assert_eq!(q.stats().replies_dropped, (100_000 - kept) as u64);
    assert!(q.is_dropping());
    let slices: Vec<&[u8]> = q.readable().collect();
    assert_eq!(slices.len(), kept);
    assert!(
        slices.iter().all(|s| *s == STATUS),
        "every queued reply is whole"
    );
}

#[test]
fn dropping_state_is_sticky_until_drained() {
    let mut q = ReplyQueue::new(2 * STATUS_COST + 1);
    q.push_reply(Reply::OperatingStatusOk).expect("first");
    q.push_reply(Reply::OperatingStatusOk).expect("second");
    assert_eq!(q.push_reply(Reply::OperatingStatusOk), Err(Dropped));
    assert!(q.is_dropping());
    q.consume(4);
    assert!(q.is_dropping(), "one slot is still queued");
    assert_eq!(
        q.push_reply(Reply::OperatingStatusOk),
        Err(Dropped),
        "room is not enough"
    );
    q.consume(4);
    assert!(!q.is_dropping());
    q.push_reply(Reply::OperatingStatusOk)
        .expect("resumes after a full drain");
}

#[test]
fn answers_are_a_prefix_never_shifted() {
    let mut q = ReplyQueue::new(4 * 40);
    let mut accepted = Vec::new();
    for row in 1..=50_u16 {
        if q.push_reply(cpr(row)).is_ok() {
            accepted.push(row);
        }
    }
    assert_eq!(accepted, [1, 2, 3, 4], "an answer prefix, then silence");
    let expect: Vec<u8> = accepted
        .iter()
        .flat_map(|r| format!("\x1b[{r};1R").into_bytes())
        .collect();
    assert_eq!(drain_all(&mut q), expect);
    assert!(q.push_reply(cpr(51)).is_ok(), "answers resume once drained");
}

#[test]
fn a_pending_slot_reserves_its_empty_answer_and_overhead() {
    let mut q = ReplyQueue::new(100);
    q.push_pending(RequestId(1), clip(Terminator::Bel))
        .expect("fits");
    assert_eq!(q.queued_bytes(), 8 + SLOT_OVERHEAD);

    let mut tight = ReplyQueue::new(8 + SLOT_OVERHEAD - 1);
    assert_eq!(
        tight.push_pending(RequestId(1), clip(Terminator::Bel)),
        Err(Dropped)
    );
    assert!(tight.is_dropping());
    assert_eq!(tight.stats().pendings_refused, 1);

    let mut kitty = ReplyQueue::new(KITTY_REPLY_MAX + SLOT_OVERHEAD);
    kitty
        .push_pending(RequestId(1), EmptyAnswer::KittyPending)
        .expect("exactly fits");
    let mut small = ReplyQueue::new(KITTY_REPLY_MAX + SLOT_OVERHEAD - 1);
    assert_eq!(
        small.push_pending(RequestId(1), EmptyAnswer::KittyPending),
        Err(Dropped)
    );
}

#[test]
fn queue_order_held_behind_pending_slot() {
    let mut q = ReplyQueue::new(REPLY_QUEUE_CAP);
    q.push_reply(cpr(1)).expect("before");
    q.push_pending(RequestId(7), clip(Terminator::Bel))
        .expect("pending");
    q.push_reply(cpr(2)).expect("held");
    assert_eq!(
        q.readable().collect::<Vec<_>>(),
        [&b"\x1b[1;1R"[..]],
        "only the prefix is readable"
    );
    assert!(q.resolve(RequestId(7), Resolution::Empty));
    assert_eq!(drain_all(&mut q), b"\x1b[1;1R\x1b]52;c;\x07\x1b[2;1R");
}

#[test]
fn resolving_an_unknown_or_resolved_id_returns_false() {
    let mut q = ReplyQueue::new(REPLY_QUEUE_CAP);
    assert!(!q.resolve(RequestId(1), Resolution::Empty));
    q.push_pending(RequestId(1), clip(Terminator::St))
        .expect("pending");
    assert!(q.resolve(RequestId(1), Resolution::Clipboard(None)));
    assert!(!q.resolve(RequestId(1), Resolution::Empty));
    assert_eq!(drain_all(&mut q), b"\x1b]52;c;\x1b\\");
}

#[test]
fn resolution_never_fails_even_when_the_queue_is_dropping() {
    let mut q = ReplyQueue::new(2 * STATUS_COST + 8 + SLOT_OVERHEAD);
    q.push_pending(RequestId(1), clip(Terminator::Bel))
        .expect("pending");
    while q.push_reply(Reply::OperatingStatusOk).is_ok() {}
    assert!(q.is_dropping());
    assert!(q.resolve(RequestId(1), Resolution::Empty));
}

#[test]
fn max_size_body_bypasses_cap() {
    let mut q = ReplyQueue::new(100);
    q.push_pending(RequestId(1), clip(Terminator::Bel))
        .expect("pending");
    let body = vec![b'x'; READ_MAX_BYTES];
    assert!(q.resolve(
        RequestId(1),
        Resolution::Clipboard(Some(ClipboardContents::new(body)))
    ));
    assert!(
        q.queued_bytes() <= 100,
        "the body is not charged to the cap"
    );
    assert_eq!(q.body_bytes(), READ_MAX_BYTES);
    let slices: Vec<&[u8]> = q.readable().collect();
    assert_eq!(slices.len(), 1, "readable in one piece");
    assert_eq!(slices[0].len(), 7 + READ_MAX_BYTES.div_ceil(3) * 4 + 1);
    assert!(slices[0].starts_with(b"\x1b]52;c;eHh4") && slices[0].ends_with(b"\x07"));
    let mut total = 0;
    loop {
        let Some(chunk) = q.readable().next().map(|s| s.len().min(4096)) else {
            break;
        };
        total += chunk;
        q.consume(chunk);
    }
    assert_eq!(total, 7 + READ_MAX_BYTES.div_ceil(3) * 4 + 1);
    assert!(q.is_empty() && q.body_bytes() == 0 && !q.is_dropping());
}

#[test]
fn a_body_over_the_limit_or_over_the_unflushed_total_becomes_the_empty_answer() {
    let mut q = ReplyQueue::new(REPLY_QUEUE_CAP);
    q.push_pending(RequestId(1), clip(Terminator::Bel))
        .expect("1");
    let big = ClipboardContents::new(vec![0; READ_MAX_BYTES + 1]);
    assert!(q.resolve(RequestId(1), Resolution::Clipboard(Some(big))));
    assert_eq!(drain_all(&mut q), b"\x1b]52;c;\x07");
    assert_eq!(q.stats().bodies_refused, 1);

    q.push_pending(RequestId(2), clip(Terminator::Bel))
        .expect("2");
    q.push_pending(RequestId(3), clip(Terminator::Bel))
        .expect("3");
    let five = || ClipboardContents::new(vec![1; 5 * 1024 * 1024]);
    assert!(q.resolve(RequestId(2), Resolution::Clipboard(Some(five()))));
    assert!(q.resolve(RequestId(3), Resolution::Clipboard(Some(five()))));
    assert_eq!(q.stats().bodies_refused, 2);
    assert_eq!(q.body_bytes(), 5 * 1024 * 1024);
}

#[test]
fn kitty_resolutions_fill_the_reservation_or_resolve_to_no_bytes() {
    let mut q = ReplyQueue::new(REPLY_QUEUE_CAP);
    q.push_pending(RequestId(1), EmptyAnswer::KittyPending)
        .expect("1");
    q.push_pending(RequestId(2), EmptyAnswer::KittyPending)
        .expect("2");
    q.push_reply(cpr(9)).expect("held");
    let resp = KittyResponse {
        id: NonZeroU32::new(5),
        number: None,
        placement: None,
        frame: None,
        message: KittyMessage::Cancelled,
    };
    assert!(q.resolve(RequestId(1), Resolution::Kitty(Some(resp))));
    assert!(
        q.queued_bytes() < KITTY_REPLY_MAX * 2 + 3 * SLOT_OVERHEAD,
        "the unused reservation is released"
    );
    assert!(q.resolve(RequestId(2), Resolution::Kitty(None)));
    assert_eq!(
        drain_all(&mut q),
        b"\x1b_Gi=5;ECANCELED:read cancelled, retry\x1b\\\x1b[9;1R"
    );
    assert!(q.is_empty());
}

#[test]
fn a_quiet_resolution_alone_empties_the_queue_and_ends_dropping() {
    let mut q = ReplyQueue::new(KITTY_REPLY_MAX + SLOT_OVERHEAD);
    q.push_pending(RequestId(1), EmptyAnswer::KittyPending)
        .expect("pending");
    assert_eq!(q.push_reply(Reply::OperatingStatusOk), Err(Dropped));
    assert!(q.is_dropping());
    assert!(q.resolve(RequestId(1), Resolution::Kitty(None)));
    assert!(
        q.is_empty() && !q.is_dropping(),
        "nothing readable, nothing left: dropping ends"
    );
}

#[test]
fn cancel_all_with_full_queue_keeps_order() {
    let mut q = ReplyQueue::new(500);
    for id in 1..=5 {
        q.push_pending(RequestId(id), clip(Terminator::Bel))
            .expect("read");
    }
    q.push_pending(RequestId(6), EmptyAnswer::KittyPending)
        .expect("file");
    for row in 1..=3 {
        q.push_reply(cpr(row)).expect("held");
    }
    assert_eq!(
        q.push_reply(cpr(4)),
        Err(Dropped),
        "the queue is at its cap"
    );
    let before = q.stats().replies_dropped;
    for id in 1..=6 {
        assert!(
            q.resolve(RequestId(id), Resolution::Empty),
            "resolution never fails"
        );
    }
    assert_eq!(q.stats().replies_dropped, before);
    let mut want = b"\x1b]52;c;\x07".repeat(5);
    want.extend_from_slice(b"\x1b[1;1R\x1b[2;1R\x1b[3;1R");
    assert_eq!(drain_all(&mut q), want);
}

#[test]
fn push_reply_refuses_a_clipboard_body_without_entering_the_dropping_state() {
    let mut q = ReplyQueue::new(REPLY_QUEUE_CAP);
    let r = Reply::ClipboardContents {
        location: ClipboardLocation::Standard,
        terminator: Terminator::Bel,
        bytes: b"x",
    };
    assert_eq!(q.push_reply(r), Err(Dropped));
    assert!(!q.is_dropping() && q.is_empty());
    assert_eq!(q.stats().bodies_rejected, 1);
}

#[test]
fn zero_byte_replies_take_no_slot() {
    let mut q = ReplyQueue::new(REPLY_QUEUE_CAP);
    let none = HostText::new_or_empty("").expect("empty");
    q.push_reply(Reply::Answerback(&none)).expect("ok");
    q.push_reply(Reply::KittyGraphics(KittyResponse {
        id: None,
        number: None,
        placement: NonZeroU32::new(1),
        frame: None,
        message: KittyMessage::Ok,
    }))
    .expect("ok");
    q.push_resolved_empty(EmptyAnswer::KittyPending)
        .expect("ok");
    assert!(q.is_empty());
}

#[test]
fn a_resolved_empty_slot_holds_its_place_in_order() {
    let mut q = ReplyQueue::new(REPLY_QUEUE_CAP);
    q.push_pending(RequestId(1), clip(Terminator::Bel))
        .expect("pending");
    q.push_resolved_empty(clip(Terminator::St))
        .expect("ninth read");
    assert!(q.readable().next().is_none());
    assert!(q.resolve(RequestId(1), Resolution::Empty));
    assert_eq!(drain_all(&mut q), b"\x1b]52;c;\x07\x1b]52;c;\x1b\\");
}

#[test]
fn a_mismatched_resolution_gives_the_slots_own_empty_answer() {
    let mut q = ReplyQueue::new(REPLY_QUEUE_CAP);
    q.push_pending(RequestId(1), clip(Terminator::Bel))
        .expect("clip");
    q.push_pending(RequestId(2), EmptyAnswer::KittyPending)
        .expect("kitty");
    assert!(q.resolve(RequestId(1), Resolution::Kitty(None)));
    assert!(q.resolve(RequestId(2), Resolution::Clipboard(None)));
    assert_eq!(q.stats().resolution_mismatches, 2);
    assert_eq!(drain_all(&mut q), b"\x1b]52;c;\x07");
}

#[test]
fn consuming_more_than_is_readable_takes_what_is_there_and_counts() {
    let mut q = ReplyQueue::new(REPLY_QUEUE_CAP);
    q.push_reply(Reply::OperatingStatusOk).expect("ok");
    q.push_pending(RequestId(1), clip(Terminator::Bel))
        .expect("pending");
    q.consume(100);
    assert_eq!(q.stats().over_consumed, 1);
    assert_eq!(q.len(), 1, "the pending slot is untouched");
}
