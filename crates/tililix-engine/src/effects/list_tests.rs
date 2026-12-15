//! Ordered effects and the independence of ids from `Effects`.

use std::borrow::Cow;

use super::{
    ClipboardLocation, DrainBudget, Effect, EffectRef, Effects, Notification, Request, RequestId,
    RequestTable, Terminator, DEFAULT_MAX_READS,
};

fn read() -> Request {
    Request::ClipboardRead {
        location: ClipboardLocation::Standard,
        terminator: Terminator::Bel,
    }
}

#[test]
fn ordered_effects_keep_byte_order_and_come_before_the_coalesced_ones() {
    let mut fx = Effects::new(DrainBudget::DEFAULT);
    fx.ring_bell();
    fx.push_request(RequestId(1), read());
    fx.push_notification(Notification {
        title: Cow::Borrowed("n"),
        body: Cow::Borrowed(""),
    });
    fx.push_cancelled(RequestId(1));
    let kinds: Vec<&str> = fx
        .iter()
        .map(|e| match e {
            EffectRef::Request(RequestId(1), _) => "request",
            EffectRef::Notify(_) => "notify",
            EffectRef::RequestCancelled(RequestId(1)) => "cancelled",
            EffectRef::Bell => "bell",
            other => panic!("{other:?}"),
        })
        .collect();
    assert_eq!(kinds, ["request", "notify", "cancelled", "bell"]);
}

#[test]
fn drain_hands_a_request_over_by_value() {
    let mut fx = Effects::new(DrainBudget::DEFAULT);
    fx.push_request(RequestId(5), read());
    match fx.drain().next() {
        Some(Effect::Request(RequestId(5), Request::ClipboardRead { .. })) => {}
        other => panic!("{other:?}"),
    }
}

#[test]
fn request_ids_engine_owned_and_clear_keeps_requests() {
    let mut table = RequestTable::new(DEFAULT_MAX_READS);
    let mut fx = Effects::new(DrainBudget::DEFAULT);
    let a = table.issue(&read()).expect("a");
    fx.push_request(a, read());
    fx.clear();
    assert!(fx.is_empty());
    assert_eq!(
        table.outstanding().collect::<Vec<_>>(),
        [a],
        "clear never touches the table"
    );
    let mut other = Effects::new(DrainBudget::DEFAULT);
    let b = table.issue(&read()).expect("b");
    other.push_request(b, read());
    assert!(b > a, "ids are unique across any number of Effects");
}
