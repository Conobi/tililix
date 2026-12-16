use super::script::{encoded, Scripted};
use crate::effects::{Answer, DrainBudget, Effect, Effects, FileAnswer, RequestId};
use crate::engine::feed::Fed;
use crate::engine::{Engine, EngineConfig};
use crate::graphics::response::KittyMessage;
use crate::storage::Size;

fn rig() -> (Engine, Effects, Scripted) {
    (
        Engine::with_config(EngineConfig::new(Size { rows: 4, cols: 10 })).expect("engine"),
        Effects::new(DrainBudget::DEFAULT),
        Scripted::default(),
    )
}

fn replies(e: &mut Engine) -> Vec<u8> {
    let all: Vec<u8> = e.replies().flatten().copied().collect();
    e.consume_replies(all.len());
    all
}

#[test]
fn a_suspending_command_stops_the_feed_after_its_last_byte() {
    let (mut e, mut fx, mut s) = rig();
    let f = e.feed_with(&mut s, b"ab\x07cd", &mut fx);
    assert_eq!(
        f,
        Fed {
            consumed: 3,
            suspended: Some(RequestId(1))
        }
    );
    assert_eq!(s.log, "ab<BEL>");
}

#[test]
fn suspended_feed_consumes_nothing() {
    // Catches: a feed that parses input while a request is outstanding.
    let (mut e, mut fx, mut s) = rig();
    e.feed_with(&mut s, b"\x07", &mut fx);
    for input in [&b"zzz"[..], b"", b"\x07\x07"] {
        let f = e.feed_with(&mut s, input, &mut fx);
        assert_eq!(
            f,
            Fed {
                consumed: 0,
                suspended: Some(RequestId(1))
            }
        );
    }
    assert_eq!(s.log, "<BEL>", "nothing was parsed or applied");
}

#[test]
fn a_stop_on_the_last_byte_still_reports_the_suspension() {
    let (mut e, mut fx, mut s) = rig();
    let f = e.feed_with(&mut s, b"ab\x07", &mut fx);
    assert_eq!(
        f,
        Fed {
            consumed: 3,
            suspended: Some(RequestId(1))
        }
    );
}

#[test]
fn cancel_resumes_suspended_feed() {
    let (mut e, mut fx, mut s) = rig();
    let kept = &b"ab\x07cd\x05"[..];
    let f = e.feed_with(&mut s, kept, &mut fx);
    assert!(e.m.cancel(&mut s, f.suspended.expect("suspended"), &mut fx));
    assert!(matches!(
        fx.drain().last(),
        Some(Effect::RequestCancelled(RequestId(1)))
    ));
    let f = e.feed_with(&mut s, &kept[f.consumed..], &mut fx);
    assert_eq!(
        f,
        Fed {
            consumed: 3,
            suspended: None
        }
    );
    assert_eq!(s.log, "ab<BEL>cd<ENQ>");
    // The typed error sits in the read's slot, before the ENQ answer.
    let mut want = encoded(KittyMessage::Cancelled);
    want.extend_from_slice(b"\x1b[0n");
    assert_eq!(replies(&mut e), want);
}

#[test]
fn an_answer_resolves_the_slot_and_resumes() {
    let (mut e, mut fx, mut s) = rig();
    let f = e.feed_with(&mut s, b"\x07\x05", &mut fx);
    let id = f.suspended.expect("suspended");
    assert!(e
        .m
        .answer(&mut s, id, Answer::File(FileAnswer::Failed), &mut fx));
    assert_eq!(
        e.feed_with(&mut s, b"\x05", &mut fx),
        Fed {
            consumed: 1,
            suspended: None
        }
    );
    let mut want = encoded(KittyMessage::Ok);
    want.extend_from_slice(b"\x1b[0n");
    assert_eq!(replies(&mut e), want);
}

#[test]
fn a_stop_without_a_request_never_drops_bytes() {
    // Catches: a feed sink that forwards a stop while no suspending request is outstanding.
    let (mut e, mut fx, mut s) = rig();
    s.stop_without_request = true;
    let f = e.feed_with(&mut s, b"a\x05b\x05c", &mut fx);
    assert_eq!(
        f,
        Fed {
            consumed: 5,
            suspended: None
        }
    );
    assert_eq!(s.log, "a<ENQ>b<ENQ>c");
    assert_eq!(e.wiring_stats().spurious_stops, 2);
}

#[test]
fn request_table_three_step_chain_resolves_one_slot() {
    let (mut e, mut fx, mut s) = rig();
    s.chain_left = 2;
    let f = e.feed_with(&mut s, b"\x07\x05", &mut fx);
    let mut id = f.suspended.expect("first link");
    for expect in [RequestId(2), RequestId(3)] {
        assert!(e
            .m
            .answer(&mut s, id, Answer::File(FileAnswer::Failed), &mut fx));
        id = e.outstanding().next().expect("the next link");
        assert_eq!(id, expect);
        assert!(
            replies(&mut e).is_empty(),
            "the slot stays pending until the last link"
        );
        assert_eq!(
            e.feed_with(&mut s, b"\x05", &mut fx).consumed,
            0,
            "still suspended"
        );
    }
    assert!(e
        .m
        .answer(&mut s, id, Answer::File(FileAnswer::Failed), &mut fx));
    assert_eq!(e.outstanding().count(), 0);
    // The ENQ left unconsumed by the suspended feeds is fed now.
    e.feed_with(&mut s, b"\x05", &mut fx);
    let mut want = encoded(KittyMessage::Ok);
    want.extend_from_slice(b"\x1b[0n");
    assert_eq!(replies(&mut e), want, "one response, then the ENQ answer");
}

#[test]
fn request_table_fourth_chain_link_refused() {
    let (mut e, mut fx, mut s) = rig();
    s.chain_left = 3;
    let mut id = e
        .feed_with(&mut s, b"\x07", &mut fx)
        .suspended
        .expect("link 1");
    for _ in 0..2 {
        e.m.answer(&mut s, id, Answer::File(FileAnswer::Failed), &mut fx);
        id = e.outstanding().next().expect("link");
    }
    e.m.answer(&mut s, id, Answer::File(FileAnswer::Failed), &mut fx);
    assert_eq!(e.outstanding().count(), 0);
    assert_eq!(e.m.table.stats().chain_refused, 1);
    assert_eq!(replies(&mut e), encoded(KittyMessage::TooDeep));
}

#[test]
fn chain_cancel_resolves_slot_once() {
    let (mut e, mut fx, mut s) = rig();
    s.chain_left = 2;
    let id = e
        .feed_with(&mut s, b"\x07", &mut fx)
        .suspended
        .expect("link 1");
    e.m.answer(&mut s, id, Answer::File(FileAnswer::Failed), &mut fx);
    let second = e.outstanding().next().expect("link 2");
    assert!(e.m.cancel(&mut s, second, &mut fx));
    assert_eq!(replies(&mut e), encoded(KittyMessage::Cancelled));
    assert!(!e.m.cancel(&mut s, second, &mut fx));
}

#[test]
fn ris_and_resize_cancel_the_suspending_request() {
    let (mut e, mut fx, mut s) = rig();
    e.feed_with(&mut s, b"\x07", &mut fx);
    e.m.on_resize(&mut s, &mut fx);
    assert_eq!(e.outstanding().count(), 0);
    e.feed_with(&mut s, b"\x07", &mut fx);
    e.m.ris(&mut s, &mut fx);
    assert_eq!(e.outstanding().count(), 0);
    let mut want = encoded(KittyMessage::Cancelled);
    want.extend(encoded(KittyMessage::Cancelled));
    assert_eq!(replies(&mut e), want);
}
