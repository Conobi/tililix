//! Adversarial loads: endless chunks, a full pool, id-probe floods, abort floods.

use tililix_engine::graphics::budget::{
    ChargeKind, Charger, GraphicsPool, Lease, NoEvictor, PaneShare,
};
use tililix_engine::graphics::limits::GraphicsLimits;
use tililix_engine::graphics::response::{KittyMessage, NoSpaceWhat};
use tililix_engine::graphics::rig::fakes::{b64, Loader};
use tililix_engine::graphics::rig::Rig;
use tililix_engine::parser::{AbortReason, Flow, StreamEvent, StreamKind};
use tililix_engine::storage::ScreenKey;
use tililix_engine::sync::Arc;

/// Charges `bytes` on a second pane of the same pool: memory this pane can never evict. The other
/// pane has the default per-screen cap, so a test that shrinks `limits` for the pane under test
/// does not shrink the hog's too.
fn hog(pool: &Arc<GraphicsPool>, _limits: &GraphicsLimits, bytes: u64) -> Lease {
    let other = PaneShare::new(&GraphicsLimits::default());
    let mut none = NoEvictor;
    Charger::new(pool, &other, ScreenKey::Primary, &mut none, None)
        .charge(bytes, ChargeKind::Pixels)
        .expect("the hog fits")
}

#[test]
fn endless_chunked_load_aborts_at_the_budget() {
    let limits = GraphicsLimits::default()
        .with_loading_bytes(20_000)
        .with_in_flight_bytes(50_000);
    let mut r = Rig::new(&limits);
    let chunk = b64(&vec![7_u8; 2_250]);
    assert_eq!(chunk.len(), 3_000);
    let mut flow = r.apc("a=t,f=32,s=100,v=100,i=1,m=1", &chunk);
    let mut chunks = 1;
    while flow == Flow::Continue && chunks < 100 {
        flow = r.apc("m=1", &chunk);
        chunks += 1;
    }
    assert_eq!(flow, Flow::AbortStream);
    assert_eq!(
        chunks, 9,
        "20,250 decoded bytes pass the 20,000-byte transfer cap"
    );
    let messages: Vec<_> = r.replies.iter().map(|x| x.message).collect();
    assert_eq!(messages, [KittyMessage::NoSpace(NoSpaceWhat::Memory)]);
    assert!(!r.host.transfers.loading());
    assert_eq!((r.host.pool.used(), r.host.pane.in_flight()), (0, 0));
    assert_eq!(r.host.pool.accounting_errors(), 0);
}

#[test]
fn pool_exhausted_mid_stream_aborts_with_enospc() {
    let limits = GraphicsLimits::default()
        .with_pool_bytes(100_000)
        .with_screen_bytes(100_000)
        .with_loading_bytes(8_000)
        .with_in_flight_bytes(8_000);
    let mut r = Rig::new(&limits);
    let held = hog(&r.host.pool, &limits, 99_000);
    let flow = r.apc("a=t,f=32,s=2,v=2,i=1", &b64(&[1; 16]));
    assert_eq!(flow, Flow::AbortStream);
    let messages: Vec<_> = r.replies.iter().map(|x| x.message).collect();
    assert_eq!(messages, [KittyMessage::NoSpace(NoSpaceWhat::Memory)]);
    assert_eq!(
        r.host.pool.used(),
        99_000,
        "only the other pane's bytes remain"
    );
    assert_eq!(
        held.bytes(),
        99_000,
        "another pane's memory is never evicted"
    );
    assert!(r.host.pool.refusals() >= 1);
    assert_eq!(r.host.pool.accounting_errors(), 0);
}

#[test]
fn a_pane_evicts_only_its_own_images_and_never_another_panes() {
    let limits = GraphicsLimits::default()
        .with_pool_bytes(100_000)
        .with_screen_bytes(700)
        .with_loading_bytes(400)
        .with_in_flight_bytes(500);
    let mut l = Loader::new(&limits);
    let held = hog(&l.pool, &limits, 5_000);
    for id in 1..=3 {
        l.send(&format!("a=t,f=32,s=2,v=2,i={id}"), &b64(&[id as u8; 16]));
    }
    let ids: Vec<u32> = l.store.images.iter().map(|t| t.ids.image_id).collect();
    assert_eq!(ids, [2, 3], "the oldest of this pane went first");
    assert!(l.transfers.stats().evictions >= 1);
    assert_eq!(held.bytes(), 5_000);
}

#[test]
fn an_id_probe_flood_is_cut_by_the_work_meter() {
    let mut l = Loader::new(&GraphicsLimits::default());
    for id in 2_147_483_647_u32..2_147_483_647 + 80_000 {
        l.store.occupied.insert(id);
    }
    let mut busy = 0;
    let mut full = 0;
    for _ in 0..100 {
        l.send("a=t,f=32,s=1,v=1,I=5", &b64(&[0; 4]));
        match l.replies.last().map(|r| r.message) {
            Some(KittyMessage::Busy) => busy += 1,
            Some(KittyMessage::NoSpace(NoSpaceWhat::ImageIds)) => full += 1,
            other => panic!("{other:?}"),
        }
    }
    assert!(full >= 1, "the first commands probe a whole block");
    assert!(
        busy >= 1,
        "then the meter refuses ({full} full, {busy} busy)"
    );
    assert!(l.store.images.is_empty());
}

#[test]
fn a_flood_of_aborted_streams_leaks_nothing() {
    let mut r = Rig::new(&GraphicsLimits::default());
    let text = b64(&[9; 4_000]);
    for round in 0..2_000 {
        r.event(StreamEvent::Begin(StreamKind::ApcKitty));
        let control = if round % 2 == 0 {
            "a=t,f=32,s=50,v=50,i=1,m=1;"
        } else {
            "m=1;"
        };
        let mut head = control.as_bytes().to_vec();
        head.extend_from_slice(&text);
        r.event(StreamEvent::Data(&head));
        r.event(StreamEvent::Abort(AbortReason::Cancelled));
        assert_eq!(r.host.pool.used(), 0, "round {round}");
    }
    assert_eq!(r.host.pane.in_flight(), 0);
    assert_eq!(r.host.pool.accounting_errors(), 0);
    assert_eq!(r.host.transfers.stats().begin_resets, 0);
    assert!(r.replies.is_empty());
}

#[test]
fn a_second_loading_transfer_cannot_exceed_the_pane_in_flight_cap() {
    let limits = GraphicsLimits::default()
        .with_loading_bytes(6_000)
        .with_in_flight_bytes(6_000);
    let mut r = Rig::new(&limits);
    r.apc("a=t,f=32,s=100,v=100,i=1,m=1", &b64(&[1; 3_000]));
    assert!(r.host.transfers.loading());
    let held = r.host.pane.in_flight();
    assert!(held >= 3_000);
    // A fresh transmission continues the loading one: there is never a second.
    let flow = r.apc("a=t,f=32,s=100,v=100,i=2,m=1", &b64(&[2; 3_100]));
    assert_eq!(
        flow,
        Flow::AbortStream,
        "3,000 + 3,100 passes the 6,000-byte cap"
    );
    assert_eq!(r.host.pane.in_flight(), 0);
}
