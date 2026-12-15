//! Direct transmissions through `Transfers`: ids, quiet, chunks, aging, refusals, inline widening.

use tililix_engine::effects::Request;
use tililix_engine::graphics::command::Command;
use tililix_engine::graphics::decode::DecodeKind;
use tililix_engine::graphics::kernels::pixel_charge;
use tililix_engine::graphics::limits::GraphicsLimits;
use tililix_engine::graphics::request::{FileMediums, Step};
use tililix_engine::graphics::response::{InvalWhat, KittyMessage, NoSpaceWhat};
use tililix_engine::graphics::rig::fakes::{b64, text, Loader};
use tililix_engine::graphics::transfer::{Purpose, LOAD_STALE_BYTES};

fn data(n: usize) -> Vec<u8> {
    (0..n).map(|i| (i * 13 + 5) as u8).collect()
}

fn reply(step: Step) -> Option<tililix_engine::graphics::response::KittyResponse> {
    match step {
        Step::Resolved(r) => r,
        other => panic!("{other:?}"),
    }
}

fn loader() -> Loader {
    Loader::new(&GraphicsLimits::default())
}

#[test]
fn a_raw_rgba_transfer_is_stored_without_a_copy_and_answered_ok() {
    let mut l = loader();
    let pixels = data(16);
    let r = reply(l.send("a=t,f=32,s=2,v=2,i=7", &b64(&pixels))).expect("a reply");
    assert_eq!(
        (r.id.map(|n| n.get()), r.message),
        (Some(7), KittyMessage::Ok)
    );
    assert!(text(&r).contains("i=7;OK"), "{}", text(&r));
    let stored = &l.store.images[0];
    assert_eq!(&*stored.pixels.bytes, pixels.as_slice());
    assert_eq!(
        (stored.ids.image_id, stored.width, stored.height),
        (7, 2, 2)
    );
    assert_eq!(stored.purpose, Purpose::Image);
    assert_eq!(
        l.pool.used(),
        pixel_charge(2, 2),
        "the staging charge became the image charge"
    );
    assert_eq!(l.pane.in_flight(), 0, "settled");
    assert_eq!(l.transfers.stats().bytes_copied_under_lock, 0);
}

#[test]
fn quiet_levels_hide_replies_as_in_kitty() {
    let mut l = loader();
    let ok = b64(&data(4));
    assert!(
        reply(l.send("a=t,f=32,s=1,v=1,i=1,q=1", &ok)).is_none(),
        "q=1 hides OK"
    );
    assert!(
        reply(l.send("a=t,f=32,s=1,v=1,i=1", &b64(&data(3)))).is_some(),
        "an error shows at q=0"
    );
    assert!(
        reply(l.send("a=t,f=32,s=1,v=1,i=1,q=1", &b64(&data(3)))).is_some(),
        "q=1 shows errors"
    );
    assert!(
        reply(l.send("a=t,f=32,s=1,v=1,i=1,q=2", &b64(&data(3)))).is_none(),
        "q=2 hides all"
    );
    assert!(
        reply(l.send("a=t,f=32,s=1,v=1,q=0", &ok)).is_none(),
        "no id, no number, no reply"
    );
}

#[test]
fn a_query_decodes_and_checks_but_stores_nothing() {
    let mut l = loader();
    let r = reply(l.send("a=q,f=32,s=1,v=1,i=31", &b64(&data(4)))).expect("a reply");
    assert_eq!(r.message, KittyMessage::Ok);
    assert!(l.store.images.is_empty());
    assert_eq!(l.pool.used(), 0);
    let bad = reply(l.send("a=q,f=32,s=1,v=1,i=31", &b64(&data(3)))).expect("a reply");
    assert_eq!(bad.message, KittyMessage::Inval(InvalWhat::ImageIncomplete));
}

#[test]
fn implicit_ids_come_from_the_high_range_and_wrap_to_its_start() {
    let mut l = loader();
    let px = b64(&data(4));
    assert!(reply(l.send("a=t,f=32,s=1,v=1", &px)).is_none());
    assert_eq!(l.store.images[0].ids.image_id, 2_147_483_647);
    assert!(reply(l.send("a=t,f=32,s=1,v=1", &px)).is_none());
    assert_eq!(l.store.images[1].ids.image_id, 2_147_483_648);
    l.transfers.set_next_auto(u32::MAX);
    l.send("a=t,f=32,s=1,v=1", &px);
    l.send("a=t,f=32,s=1,v=1", &px);
    assert_eq!(l.store.images[2].ids.image_id, u32::MAX);
    assert_eq!(
        l.store.images[3].ids.image_id,
        2_147_483_647 + 2,
        "wrapped past the two ids in use"
    );
}

#[test]
fn an_image_number_gets_an_assigned_id_and_replies_with_both() {
    let mut l = loader();
    let r = reply(l.send("a=t,f=32,s=1,v=1,I=13", &b64(&data(4)))).expect("a reply");
    assert_eq!(
        (r.id.map(|n| n.get()), r.number.map(|n| n.get())),
        (Some(2_147_483_647), Some(13))
    );
    assert_eq!(l.store.images[0].ids.image_number, 13);
}

#[test]
fn id_and_number_together_are_refused_with_both_in_the_reply() {
    let mut l = loader();
    let r = reply(l.send("a=t,f=32,s=1,v=1,i=4,I=5", &b64(&data(4)))).expect("a reply");
    assert_eq!(r.message, KittyMessage::Inval(InvalWhat::IdAndNumber));
    assert_eq!(
        (r.id.map(|n| n.get()), r.number.map(|n| n.get())),
        (Some(4), Some(5))
    );
    assert!(l.store.images.is_empty());
    assert_eq!(
        l.pool.used(),
        0,
        "the refused command's payload was never charged"
    );
}

#[test]
fn a_block_of_occupied_ids_costs_one_probe_budget_and_answers_enospc() {
    let mut l = loader();
    for id in 2_147_483_647..2_147_483_647 + 1_024 {
        l.store.occupied.insert(id);
    }
    let r = reply(l.send("a=t,f=32,s=1,v=1,I=5", &b64(&data(4)))).expect("a reply");
    assert_eq!(r.message, KittyMessage::NoSpace(NoSpaceWhat::ImageIds));
    let again = reply(l.send("a=t,f=32,s=1,v=1,I=5", &b64(&data(4)))).expect("a reply");
    assert_eq!(
        again.message,
        KittyMessage::Ok,
        "the cursor stayed advanced past the block"
    );
}

#[test]
fn id_assignment_is_metered() {
    let limits = GraphicsLimits::default()
        .with_work_burst(100)
        .with_work_per_byte(0);
    let mut l = Loader::new(&limits);
    for id in 2_147_483_647..2_147_483_647 + 5 {
        l.store.occupied.insert(id);
    }
    let r = reply(l.send("a=t,f=32,s=1,v=1,I=5", &b64(&data(4)))).expect("a reply");
    assert_eq!(
        r.message,
        KittyMessage::Busy,
        "two probes at 64 units exceed 100"
    );
}

#[test]
fn invalid_first_chunks_are_refused_before_any_charge() {
    let mut l = loader();
    let px = b64(&data(4));
    let cases: [(&str, KittyMessage); 7] = [
        (
            "a=t,f=32,v=2,i=1",
            KittyMessage::Inval(InvalWhat::DimensionsRequired),
        ),
        (
            "a=t,f=32,s=10001,v=1,i=1",
            KittyMessage::Inval(InvalWhat::DimensionsTooLarge),
        ),
        (
            "a=t,f=32,s=9000,v=9000,i=1",
            KittyMessage::Inval(InvalWhat::DimensionsTooLarge),
        ),
        (
            "a=t,f=7,s=1,v=1,i=1",
            KittyMessage::Inval(InvalWhat::UnsupportedFormat),
        ),
        (
            "a=t,f=32,s=1,v=1,i=1,o=q",
            KittyMessage::Inval(InvalWhat::UnsupportedCompression),
        ),
        (
            "a=t,f=32,s=1,v=1,i=1,t=s",
            KittyMessage::Inval(InvalWhat::UnsupportedMedium),
        ),
        (
            "a=t,f=32,s=1,v=1,i=1,t=f",
            KittyMessage::Inval(InvalWhat::UnsupportedMedium),
        ),
    ];
    for (control, want) in cases {
        let r = reply(l.send(control, &px)).expect(control);
        assert_eq!(r.message, want, "{control}");
    }
    assert_eq!(l.pool.used(), 0);
    assert!(
        l.requests.issued.is_empty(),
        "file-medium-off-creates-no-request"
    );
    l.mediums = FileMediums::On;
    let shm = reply(l.send("a=t,f=32,s=1,v=1,i=1,t=s", &px)).expect("a reply");
    assert_eq!(
        shm.message,
        KittyMessage::Inval(InvalWhat::UnsupportedMedium),
        "shared memory is always refused"
    );
    assert!(l.requests.issued.is_empty());
}

#[test]
fn a_payload_of_the_wrong_length_is_refused_and_leaves_nothing_charged() {
    let mut l = loader();
    let short = reply(l.send("a=t,f=32,s=2,v=2,i=1", &b64(&data(12)))).expect("a reply");
    assert_eq!(
        short.message,
        KittyMessage::Inval(InvalWhat::ImageIncomplete)
    );
    let long = reply(l.send("a=t,f=32,s=2,v=2,i=1", &b64(&data(40)))).expect("a reply");
    assert_eq!(long.message, KittyMessage::Inval(InvalWhat::InvalidData));
    let bad = reply(l.send("a=t,f=32,s=2,v=2,i=1", b"!!!!")).expect("a reply");
    assert_eq!(bad.message, KittyMessage::Inval(InvalWhat::InvalidData));
    assert!(l.store.images.is_empty());
    assert_eq!(l.pool.used(), 0);
    assert_eq!(l.pane.in_flight(), 0);
}

#[test]
fn chunks_continue_ignore_other_keys_and_finish_on_m0() {
    let mut l = loader();
    let pixels = data(16);
    let text24 = b64(&pixels);
    assert_eq!(text24.len(), 24);
    assert_eq!(l.send("a=t,f=32,s=2,v=2,i=9,m=1", &text24[..8]), Step::More);
    assert!(l.transfers.loading());
    assert!(l.pool.used() > 0, "staging is charged while loading");
    assert_eq!(
        l.send("i=99,f=24,s=7,m=1", &text24[8..16]),
        Step::More,
        "keys other than m and q are ignored"
    );
    let r = reply(l.send("m=0", &text24[16..])).expect("a reply");
    assert_eq!(
        (r.id.map(|n| n.get()), r.message),
        (Some(9), KittyMessage::Ok)
    );
    assert_eq!(&*l.store.images[0].pixels.bytes, pixels.as_slice());
    assert!(!l.transfers.loading());
    assert_eq!(l.pane.in_flight(), 0);
}

#[test]
fn a_chunked_transfer_that_is_too_short_is_refused_at_the_last_chunk() {
    let mut l = loader();
    let text = b64(&data(12));
    assert_eq!(l.send("a=t,f=32,s=2,v=2,i=9,m=1", &text[..8]), Step::More);
    let r = reply(l.send("m=0", &text[8..])).expect("a reply");
    assert_eq!(r.message, KittyMessage::Inval(InvalWhat::ImageIncomplete));
    assert_eq!(l.pool.used(), 0);
}

#[test]
fn any_other_action_drops_a_loading_transfer() {
    let mut l = loader();
    let text = b64(&data(16));
    l.send("a=t,f=32,s=2,v=2,i=9,m=1", &text[..8]);
    l.send("a=d,d=a", b"");
    assert!(matches!(l.others[0], Command { .. }));
    assert!(!l.transfers.loading());
    assert_eq!(l.pool.used(), 0);
    l.send("a=t,f=32,s=2,v=2,i=9,m=1", &text[..8]);
    l.send("a=q,f=32,s=1,v=1,i=2", &b64(&data(4)));
    assert!(!l.transfers.loading(), "a query is not a continuation");
}

#[test]
fn a_stale_loading_transfer_is_dropped_at_the_next_begin() {
    let mut l = loader();
    l.send("a=t,f=32,s=2,v=2,i=9,m=1", &b64(&data(16))[..8]);
    l.transfers.on_apc_bytes(LOAD_STALE_BYTES);
    l.transfers.begin_apc();
    assert!(l.transfers.loading(), "exactly the limit is still fresh");
    l.transfers.on_apc_bytes(1);
    l.transfers.begin_apc();
    assert!(!l.transfers.loading());
    assert_eq!(l.transfers.stats().stale_loads, 1);
    assert_eq!(l.pool.used(), 0);
}

#[test]
fn abort_load_and_reset_release_the_staging_charge() {
    let mut l = loader();
    l.send("a=t,f=32,s=2,v=2,i=9,m=1", &b64(&data(16))[..8]);
    assert!(l.pool.used() > 0);
    l.transfers.abort_load();
    assert_eq!((l.pool.used(), l.transfers.loading()), (0, false));
    l.send("a=t,f=32,s=2,v=2,i=9,m=1", &b64(&data(16))[..8]);
    assert_eq!(l.transfers.reset(), None, "nothing was pending");
    assert_eq!((l.pool.used(), l.transfers.loading()), (0, false));
}

#[test]
fn raw_rgb_is_widened_inline_up_to_the_threshold_and_metered() {
    let mut l = loader();
    let rgb = data(6);
    reply(l.send("a=t,f=24,s=2,v=1,i=3", &b64(&rgb)));
    let want = [rgb[0], rgb[1], rgb[2], 255, rgb[3], rgb[4], rgb[5], 255];
    assert_eq!(&*l.store.images[0].pixels.bytes, &want);
    assert_eq!(l.transfers.stats().bytes_copied_under_lock, 8);
    assert_eq!(l.pane.in_flight(), 0, "the input lease was released");
    assert_eq!(l.pool.used(), pixel_charge(2, 1));

    let tight = GraphicsLimits::default()
        .with_work_burst(5)
        .with_work_per_byte(0);
    let mut busy = Loader::new(&tight);
    let r = reply(busy.send("a=t,f=24,s=8,v=1,i=3", &b64(&data(24)))).expect("a reply");
    assert_eq!(
        r.message,
        KittyMessage::Busy,
        "8 pixels cost 8 units, the meter holds 5"
    );
    assert_eq!(busy.pool.used(), 0);
}

#[test]
fn raw_rgb_over_the_threshold_becomes_a_worker_job_that_copies_nothing_under_the_lock() {
    let mut l = loader();
    l.transfers.set_inline_widen_pixels(1);
    let rgb = data(6);
    let step = l.send("a=t,f=24,s=2,v=1,i=3", &b64(&rgb));
    let Step::Suspended(id) = step else {
        panic!("{step:?}")
    };
    assert_eq!(l.transfers.pending(), Some(id));
    let (_, request) = l.requests.take().expect("a request");
    let Request::Decode(job) = request else {
        panic!("{request:?}")
    };
    assert_eq!(
        job.kind,
        DecodeKind::WidenRgb {
            width: 2,
            height: 1
        }
    );
    assert_eq!(job.input, rgb);
    assert_eq!(job.output_lease.bytes(), pixel_charge(2, 1));
    assert_eq!(l.transfers.stats().bytes_copied_under_lock, 0);
}

#[test]
fn a_refused_request_replies_enomem_and_releases_everything() {
    let mut l = loader();
    l.transfers.set_inline_widen_pixels(1);
    l.requests.refuse = true;
    let r = reply(l.send("a=t,f=24,s=2,v=1,i=3", &b64(&data(6)))).expect("a reply");
    assert_eq!(r.message, KittyMessage::NoMem);
    assert_eq!((l.pool.used(), l.transfers.pending()), (0, None));
}

#[test]
fn a_pool_that_cannot_hold_the_image_replies_enospc_and_evicts_only_its_own_images() {
    let limits = GraphicsLimits::default()
        .with_pool_bytes(600)
        .with_screen_bytes(600)
        .with_loading_bytes(400)
        .with_in_flight_bytes(500);
    let mut l = Loader::new(&limits);
    reply(l.send("a=t,f=32,s=2,v=2,i=1", &b64(&data(16))));
    reply(l.send("a=t,f=32,s=2,v=2,i=2", &b64(&data(16))));
    assert_eq!(l.store.images.len(), 2, "256 + 256 fit in 600");
    reply(l.send("a=t,f=32,s=2,v=2,i=3", &b64(&data(16))));
    assert_eq!(
        l.store.images.len(),
        2,
        "the oldest was evicted to make room"
    );
    assert_eq!(l.store.images[0].ids.image_id, 2);
    assert!(l.transfers.stats().evictions >= 1);
}
