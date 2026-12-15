//! The queue and the table used the way the engine will: issue, reserve, hold, resolve.
// `clippy.toml` flags `sync::{Arc, atomic}` even through the re-export (see `src/effects/mod.rs`).
#![allow(clippy::disallowed_types)]

use tililix_engine::effects::{
    ClipboardContents, ClipboardLocation, Dropped, EmptyAnswer, Reply, ReplyQueue, Request,
    RequestId, RequestTable, Resolution, Terminator, DEFAULT_MAX_READS, REPLY_QUEUE_CAP,
};

fn read(t: Terminator) -> Request {
    Request::ClipboardRead {
        location: ClipboardLocation::Standard,
        terminator: t,
    }
}

/// What the engine does for an `OSC 52 ?`: a request and a pending slot, or an empty slot in order.
fn ask(t: &mut RequestTable, q: &mut ReplyQueue, req: &Request) -> Option<RequestId> {
    let kind = req.kind();
    match t.issue(req) {
        Some(id) => match q.push_pending(id, kind.empty_answer()) {
            Ok(()) => Some(id),
            Err(Dropped) => {
                t.revoke(id);
                None
            }
        },
        None => {
            let _ = q.push_resolved_empty(kind.empty_answer());
            None
        }
    }
}

fn all(q: &mut ReplyQueue) -> Vec<u8> {
    let v: Vec<u8> = q.readable().flatten().copied().collect();
    q.consume(v.len());
    v
}

#[test]
fn reply_order_kept_across_pending_read() {
    let (mut t, mut q) = (
        RequestTable::new(DEFAULT_MAX_READS),
        ReplyQueue::new(REPLY_QUEUE_CAP),
    );
    let id = ask(&mut t, &mut q, &read(Terminator::Bel)).expect("request");
    q.push_reply(Reply::Da2 { firmware: 0 })
        .expect("DA held behind the read");
    assert!(all(&mut q).is_empty());
    let taken = t.take(id).expect("answered");
    let body = ClipboardContents::new(b"hi".to_vec());
    assert!(q.resolve(taken.slot, Resolution::Clipboard(Some(body))));
    assert_eq!(all(&mut q), b"\x1b]52;c;aGk=\x07\x1b[>1;0;0c");
}

#[test]
fn clipboard_reads_capped_at_eight_rest_empty_in_order() {
    let (mut t, mut q) = (
        RequestTable::new(DEFAULT_MAX_READS),
        ReplyQueue::new(REPLY_QUEUE_CAP),
    );
    let ids: Vec<RequestId> = (0..100)
        .filter_map(|_| ask(&mut t, &mut q, &read(Terminator::Bel)))
        .collect();
    assert_eq!(ids.len(), 8);
    assert_eq!(q.len(), 100);
    for (n, id) in ids.iter().enumerate().rev() {
        let taken = t.take(*id).expect("answered");
        let body = ClipboardContents::new(format!("r{n}").into_bytes());
        assert!(q.resolve(taken.slot, Resolution::Clipboard(Some(body))));
        if n > 0 {
            assert!(
                all(&mut q).is_empty(),
                "nothing leaves until the first read is answered"
            );
        }
    }
    let out = all(&mut q);
    let mut want = Vec::new();
    for n in 0..8 {
        want.extend_from_slice(
            format!("\x1b]52;c;{}\x07", b64(format!("r{n}").as_bytes())).as_bytes(),
        );
    }
    want.extend_from_slice(&b"\x1b]52;c;\x07".repeat(92));
    assert_eq!(out, want);
}

fn b64(bytes: &[u8]) -> String {
    const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut s = String::new();
    for c in bytes.chunks(3) {
        let n = c
            .iter()
            .enumerate()
            .fold(0_u32, |a, (i, b)| a | (u32::from(*b) << (16 - 8 * i)));
        for i in 0..4 {
            s.push(if i <= c.len() {
                A[((n >> (18 - 6 * i)) & 63) as usize] as char
            } else {
                '='
            });
        }
    }
    s
}

#[test]
fn a_hundred_thousand_reads_stop_at_the_cap_and_resolution_never_fails() {
    let (mut t, mut q) = (
        RequestTable::new(DEFAULT_MAX_READS),
        ReplyQueue::new(REPLY_QUEUE_CAP),
    );
    let ids: Vec<RequestId> = (0..100_000)
        .filter_map(|_| ask(&mut t, &mut q, &read(Terminator::St)))
        .collect();
    assert_eq!(
        ids.len(),
        8,
        "no request for a read that gets an empty slot"
    );
    assert!(q.queued_bytes() <= REPLY_QUEUE_CAP);
    assert!(q.is_dropping());
    for id in ids {
        let taken = t.take(id).expect("answered");
        assert!(
            q.resolve(taken.slot, Resolution::Empty),
            "resolution of the ones that fit never fails"
        );
    }
}

#[test]
fn a_pending_slot_that_does_not_fit_issues_no_request() {
    let (mut t, mut q) = (RequestTable::new(DEFAULT_MAX_READS), ReplyQueue::new(10));
    assert_eq!(ask(&mut t, &mut q, &read(Terminator::Bel)), None);
    assert_eq!(t.outstanding().count(), 0, "revoked");
    assert!(q.is_dropping());
}

#[test]
fn ris_cancels_pending_reads_keeps_held_replies() {
    let (mut t, mut q) = (
        RequestTable::new(DEFAULT_MAX_READS),
        ReplyQueue::new(REPLY_QUEUE_CAP),
    );
    let a = ask(&mut t, &mut q, &read(Terminator::Bel)).expect("a");
    let b = ask(&mut t, &mut q, &read(Terminator::St)).expect("b");
    for row in 1..=3 {
        q.push_reply(Reply::CursorPosition { row, col: 1 })
            .expect("held");
    }
    let ids: Vec<RequestId> = t.outstanding().collect();
    for id in &ids {
        let taken = t.take(*id).expect("cancelled");
        assert!(q.resolve(taken.slot, Resolution::Empty));
    }
    assert_eq!(
        all(&mut q),
        b"\x1b]52;c;\x07\x1b]52;c;\x1b\\\x1b[1;1R\x1b[2;1R\x1b[3;1R"
    );
    assert_eq!(t.take(a), None, "a later answer is ignored");
    assert_eq!(t.take(b), None);
}

#[test]
fn a_cancelled_suspending_request_resolves_its_slot_with_the_given_reply() {
    use tililix_engine::effects::{DecodeJob, DecodeKind, Lease};
    use tililix_engine::sync::atomic::AtomicBool;
    use tililix_engine::sync::Arc;
    let (mut t, mut q) = (
        RequestTable::new(DEFAULT_MAX_READS),
        ReplyQueue::new(REPLY_QUEUE_CAP),
    );
    let job = Request::Decode(DecodeJob {
        kind: DecodeKind::Png,
        input: vec![],
        input_lease: Lease::new(0),
        output_lease: Lease::new(0),
        cancel: Arc::new(AtomicBool::new(false)),
    });
    let id = ask(&mut t, &mut q, &job).expect("decode");
    q.push_reply(Reply::OperatingStatusOk).expect("held");
    assert_eq!(t.suspended(), Some(id));
    let taken = t.take(id).expect("cancel");
    t.settle();
    assert!(q.resolve(taken.slot, Resolution::Kitty(None)));
    assert_eq!(all(&mut q), b"\x1b[0n");
    assert_eq!(t.suspended(), None, "the suspension is cleared");
    let _ = EmptyAnswer::KittyPending;
}
