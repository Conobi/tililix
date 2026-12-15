//! Ids, the read cap and the suspending chain, through the table's own API plus a queue.
// `clippy.toml` flags `sync::{Arc, atomic}` even through the re-export (see `src/effects/mod.rs`).
#![allow(clippy::disallowed_types)]

use tililix_engine::effects::{
    ClipboardLocation, DecodeJob, DecodeKind, EmptyAnswer, FileMedium, KittyMessage, KittyResponse,
    Lease, MediumRead, ReplyQueue, Request, RequestId, RequestKind, RequestTable, Resolution,
    Terminator, DEFAULT_MAX_READS, REPLY_QUEUE_CAP, SUSPEND_CHAIN_MAX,
};
use tililix_engine::sync::atomic::AtomicBool;
use tililix_engine::sync::Arc;

fn read() -> Request {
    Request::ClipboardRead {
        location: ClipboardLocation::Standard,
        terminator: Terminator::Bel,
    }
}

fn file() -> Request {
    Request::ReadFile(MediumRead {
        medium: FileMedium::File,
        path: b"/tmp/a".to_vec().into_boxed_slice(),
        offset: 0,
        size: 0,
        max_bytes: 8,
        lease: Lease::new(8),
        cancel: Arc::new(AtomicBool::new(false)),
    })
}

fn decode() -> Request {
    Request::Decode(DecodeJob {
        kind: DecodeKind::Png,
        input: vec![0],
        input_lease: Lease::new(1),
        output_lease: Lease::new(1),
        cancel: Arc::new(AtomicBool::new(false)),
    })
}

#[test]
fn ids_are_monotonic_and_start_above_zero() {
    let mut t = RequestTable::new(DEFAULT_MAX_READS);
    let a = t.issue(&read()).expect("a");
    let b = t.issue(&read()).expect("b");
    assert!(RequestId(0) < a && a < b);
    assert_eq!(t.outstanding().collect::<Vec<_>>(), [a, b]);
}

#[test]
fn the_ninth_unresolved_read_is_refused_and_a_resolved_one_frees_a_place() {
    let mut t = RequestTable::new(DEFAULT_MAX_READS);
    let ids: Vec<_> = (0..8)
        .map(|_| t.issue(&read()).expect("within the cap"))
        .collect();
    assert_eq!(t.issue(&read()), None);
    assert_eq!(t.stats().reads_refused, 1);
    assert!(t.take(ids[0]).is_some());
    let next = t.issue(&read()).expect("a place is free again");
    assert!(next > ids[7], "ids are never reused");
}

#[test]
fn a_zero_read_cap_refuses_every_read_but_not_a_file() {
    let mut t = RequestTable::new(0);
    assert_eq!(t.issue(&read()), None);
    assert!(t.issue(&file()).is_some());
}

#[test]
fn a_second_concurrent_suspending_request_is_refused() {
    let mut t = RequestTable::new(DEFAULT_MAX_READS);
    let first = t.issue(&file()).expect("first");
    assert_eq!(t.suspended(), Some(first));
    assert_eq!(t.issue(&decode()), None);
    assert_eq!(t.issue(&file()), None);
    assert_eq!(t.stats().suspend_refused, 2);
    assert!(
        t.issue(&read()).is_some(),
        "reads are independent of the suspension"
    );
}

#[test]
fn request_table_three_step_chain_resolves_one_slot() {
    let mut t = RequestTable::new(DEFAULT_MAX_READS);
    let mut q = ReplyQueue::new(REPLY_QUEUE_CAP);

    let first = t.issue(&file()).expect("link 1");
    assert_eq!(t.slot_of(first), Some(first));
    q.push_pending(first, EmptyAnswer::KittyPending)
        .expect("reserved once");

    let taken = t.take(first).expect("answered");
    assert_eq!(
        (taken.kind, taken.slot, taken.link),
        (RequestKind::ReadFile, first, 1)
    );
    let second = t.issue(&decode()).expect("link 2, from inside answer");
    assert_ne!(second, first);
    assert_eq!(t.slot_of(second), Some(first));
    assert_eq!(
        t.outstanding().collect::<Vec<_>>(),
        [second],
        "never two outstanding"
    );

    let taken = t.take(second).expect("answered");
    assert_eq!((taken.slot, taken.link), (first, 2));
    let third = t.issue(&decode()).expect("link 3");
    let taken = t.take(third).expect("answered");
    assert_eq!((taken.slot, taken.link), (first, 3));
    t.settle();

    assert_eq!(q.len(), 1, "one Pending slot for the whole chain");
    let response = KittyResponse {
        id: std::num::NonZeroU32::new(1),
        number: None,
        placement: None,
        frame: None,
        message: KittyMessage::Ok,
    };
    assert!(q.resolve(taken.slot, Resolution::Kitty(Some(response))));
    assert_eq!(t.outstanding().count(), 0);
    assert_eq!(SUSPEND_CHAIN_MAX, 3);
}

#[test]
fn request_table_fourth_chain_link_refused() {
    let mut t = RequestTable::new(DEFAULT_MAX_READS);
    let mut id = t.issue(&file()).expect("1");
    for _ in 0..2 {
        t.take(id).expect("answered");
        id = t.issue(&decode()).expect("2 and 3");
    }
    t.take(id).expect("answered");
    assert_eq!(t.issue(&decode()), None, "a fourth link");
    assert_eq!(t.stats().chain_refused, 1);
    let fresh = t
        .issue(&file())
        .expect("the refusal closed the chain: a new command may start");
    assert_eq!(t.slot_of(fresh), Some(fresh));
}

#[test]
fn the_chain_window_is_used_once_and_settle_closes_it() {
    let mut t = RequestTable::new(DEFAULT_MAX_READS);
    let a = t.issue(&file()).expect("a");
    t.take(a).expect("answered");
    let b = t.issue(&decode()).expect("continues");
    assert_eq!(t.issue(&decode()), None, "the window was consumed by b");
    t.take(b).expect("answered");
    t.settle();
    let c = t.issue(&decode()).expect("a new command");
    assert_eq!(
        t.slot_of(c),
        Some(c),
        "after settle it starts its own chain"
    );
}

#[test]
fn a_read_issued_inside_the_window_does_not_use_it() {
    let mut t = RequestTable::new(DEFAULT_MAX_READS);
    let a = t.issue(&file()).expect("a");
    t.take(a).expect("answered");
    let r = t.issue(&read()).expect("read");
    assert_eq!(t.slot_of(r), Some(r));
    let b = t.issue(&decode()).expect("still continues the chain");
    assert_eq!(t.slot_of(b), Some(a));
}

#[test]
fn chain_cancel_resolves_slot_once() {
    let mut t = RequestTable::new(DEFAULT_MAX_READS);
    let mut q = ReplyQueue::new(REPLY_QUEUE_CAP);
    let first = t.issue(&file()).expect("1");
    q.push_pending(first, EmptyAnswer::KittyPending)
        .expect("reserved");
    t.take(first).expect("answered");
    let second = t.issue(&decode()).expect("2");
    let cancelled = t.take(second).expect("cancel at link 2");
    assert_eq!(cancelled.slot, first);
    t.settle();
    assert!(q.resolve(cancelled.slot, Resolution::Kitty(None)));
    assert!(
        !q.resolve(cancelled.slot, Resolution::Kitty(None)),
        "the slot resolves once"
    );
    assert_eq!(t.take(second), None, "a late answer finds nothing");
}

#[test]
fn unknown_or_repeated_answer_ignored() {
    let mut t = RequestTable::new(DEFAULT_MAX_READS);
    assert_eq!(t.take(RequestId(99)), None);
    let id = t.issue(&read()).expect("read");
    assert!(t.take(id).is_some());
    assert_eq!(t.take(id), None);
}

#[test]
fn a_revoked_request_frees_its_place_and_burns_its_id() {
    let mut t = RequestTable::new(1);
    let a = t.issue(&read()).expect("a");
    assert_eq!(t.issue(&read()), None);
    assert!(t.revoke(a));
    assert!(!t.revoke(a));
    let b = t.issue(&read()).expect("room again");
    assert!(b > a);
}

#[test]
fn a_taken_clipboard_kind_remembers_its_terminator() {
    let mut t = RequestTable::new(DEFAULT_MAX_READS);
    let id = t
        .issue(&Request::ClipboardRead {
            location: ClipboardLocation::Primary,
            terminator: Terminator::St,
        })
        .expect("read");
    let taken = t.take(id).expect("taken");
    assert_eq!(
        taken.kind.empty_answer(),
        EmptyAnswer::ClipboardRead {
            location: ClipboardLocation::Primary,
            terminator: Terminator::St
        }
    );
}
