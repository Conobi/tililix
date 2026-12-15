//! The APC machine: control buffer, drained refusals, aborts, graphics off, chunk independence.

use tililix_engine::effects::Request;
use tililix_engine::graphics::decode::run;
use tililix_engine::graphics::limits::GraphicsLimits;
use tililix_engine::graphics::request::Step;
use tililix_engine::graphics::response::{InvalWhat, KittyMessage};
use tililix_engine::graphics::rig::fakes::b64;
use tililix_engine::graphics::rig::png::solid;
use tililix_engine::graphics::rig::Rig;
use tililix_engine::parser::{AbortReason, Flow, StreamEvent, StreamKind};

fn data(n: usize) -> Vec<u8> {
    (0..n).map(|i| (i * 11 + 3) as u8).collect()
}

fn rig() -> Rig {
    Rig::new(&GraphicsLimits::default())
}

fn begin(r: &mut Rig) -> Flow {
    r.event(StreamEvent::Begin(StreamKind::ApcKitty))
}

fn messages(r: &Rig) -> Vec<KittyMessage> {
    r.replies.iter().map(|x| x.message).collect()
}

#[test]
fn a_whole_apc_stores_the_image_and_replies_through_the_callback() {
    let mut r = rig();
    let pixels = data(16);
    assert_eq!(r.apc("a=t,f=32,s=2,v=2,i=7", &b64(&pixels)), Flow::Continue);
    assert_eq!(messages(&r), [KittyMessage::Ok]);
    assert_eq!(&*r.host.store.images[0].pixels.bytes, pixels.as_slice());
    assert_eq!(r.host.pane.in_flight(), 0);
}

#[test]
fn abort_before_end_has_no_effect_apc_g() {
    let mut r = rig();
    let text = b64(&data(16));
    begin(&mut r);
    let mut part = b"a=t,f=32,s=2,v=2,i=7;".to_vec();
    part.extend_from_slice(&text[..8]);
    assert_eq!(r.event(StreamEvent::Data(&part)), Flow::Continue);
    assert!(
        r.host.pool.used() > 0,
        "staging is charged while the payload arrives"
    );
    r.event(StreamEvent::Abort(AbortReason::Cancelled));
    assert!(r.replies.is_empty(), "a cancelled stream replies nothing");
    assert!(r.host.store.images.is_empty());
    assert_eq!((r.host.pool.used(), r.host.pane.in_flight()), (0, 0));

    r.apc("a=t,f=32,s=2,v=2,i=9,m=1", &text[..8]);
    assert!(r.host.transfers.loading());
    begin(&mut r);
    r.event(StreamEvent::Data(b"m=1;"));
    r.event(StreamEvent::Abort(AbortReason::Cancelled));
    assert!(
        !r.host.transfers.loading(),
        "an abort drops an unfinished chunked transfer"
    );
    assert_eq!(r.host.pool.used(), 0);
}

#[test]
fn a_parser_budget_abort_replies_enospc_once_the_ids_are_known() {
    let mut r = rig();
    begin(&mut r);
    r.event(StreamEvent::Data(b"a=t,f=32,s=2,v=2,i=7;AAAA"));
    r.event(StreamEvent::Abort(AbortReason::OverBudget));
    assert_eq!(messages(&r).len(), 1);
    assert!(matches!(messages(&r)[0], KittyMessage::NoSpace(_)));
    let mut q = rig();
    begin(&mut q);
    q.event(StreamEvent::Data(b"a=t,f=32,s=2,v=2,i=7,q=2;AAAA"));
    q.event(StreamEvent::Abort(AbortReason::OverBudget));
    assert!(q.replies.is_empty(), "q=2 hides it");
}

#[test]
fn graphics_off_skips_the_stream_and_replies_nothing_not_even_to_a_query() {
    let mut r = rig();
    r.host.graphics_on = false;
    assert_eq!(begin(&mut r), Flow::AbortStream);
    assert_eq!(
        r.apc("a=q,f=32,s=1,v=1,i=1", &b64(&data(4))),
        Flow::AbortStream
    );
    assert!(r.replies.is_empty());
}

#[test]
fn the_control_section_is_bounded_and_the_reply_names_the_ids_seen() {
    let mut r = rig();
    begin(&mut r);
    let mut control = b"a=t,i=33,I=0,p=2,".to_vec();
    control.extend(std::iter::repeat_n(b'x', 2_000));
    let mut flow = Flow::Continue;
    for piece in control.chunks(100) {
        flow = r.event(StreamEvent::Data(piece));
        if flow != Flow::Continue {
            break;
        }
    }
    assert_eq!(flow, Flow::AbortStream);
    let reply = r.replies[0];
    assert_eq!(
        reply.message,
        KittyMessage::Inval(InvalWhat::ControlTooLong)
    );
    assert_eq!(reply.id.map(|n| n.get()), Some(33));
    assert_eq!(reply.placement.map(|n| n.get()), Some(2));
    assert_eq!(r.host.pool.used(), 0);
    assert_eq!(
        r.apc("a=t,f=32,s=1,v=1,i=1", &b64(&data(4))),
        Flow::Continue,
        "back to idle"
    );

    let mut quiet = rig();
    begin(&mut quiet);
    quiet.event(StreamEvent::Data(b"i=33,q=2,"));
    quiet.event(StreamEvent::Data(&vec![b'x'; 2_000]));
    assert!(quiet.replies.is_empty());
}

#[test]
fn a_refused_first_chunk_is_drained_never_staged_and_answered_at_end() {
    let mut r = rig();
    begin(&mut r);
    r.event(StreamEvent::Data(b"a=t,f=7,s=1,v=1,i=1;"));
    let chunk = vec![b'A'; 65_536];
    for _ in 0..32 {
        assert_eq!(r.event(StreamEvent::Data(&chunk)), Flow::Continue);
        assert_eq!(
            r.host.pool.used(),
            0,
            "a refused command's payload costs no memory"
        );
    }
    assert!(r.replies.is_empty(), "no early reply");
    r.event(StreamEvent::End(tililix_engine::parser::Terminator::St));
    assert_eq!(
        messages(&r),
        [KittyMessage::Inval(InvalWhat::UnsupportedFormat)]
    );
}

#[test]
fn other_actions_are_handed_to_the_host_and_their_payload_is_ignored() {
    let mut r = rig();
    r.apc("a=d,d=a", b"junkjunk");
    assert_eq!(r.host.others.len(), 1);
    assert_eq!(r.host.pool.used(), 0);
}

#[test]
fn a_command_that_raises_a_request_returns_stop() {
    let mut r = rig();
    let png = solid(2, 2, [1, 2, 3, 4]);
    assert_eq!(r.apc("a=t,f=100,i=4", &b64(&png)), Flow::Stop);
    assert!(r.replies.is_empty());
    let (id, request) = r.requests.take().expect("a request");
    let Request::Decode(job) = request else {
        panic!("{request:?}")
    };
    assert_eq!(r.host.transfers.pending(), Some(id));
    let step = r.answer_decode(id, run(job));
    assert!(matches!(step, Step::Resolved(Some(_))));
    assert_eq!(messages(&r), [KittyMessage::Ok]);
}

#[test]
fn a_begin_inside_an_open_string_resets_and_is_counted() {
    let mut r = rig();
    begin(&mut r);
    r.event(StreamEvent::Data(b"a=t,f=32,s=2,v=2,i=7;AAAA"));
    begin(&mut r);
    assert_eq!(r.host.transfers.stats().begin_resets, 1);
    assert_eq!(r.host.pool.used(), 0, "the old staging was released");
}

#[test]
fn apc_results_do_not_depend_on_slicing() {
    let pixels = data(16);
    let mut bytes = b"a=t,f=32,s=2,v=2,i=7;".to_vec();
    bytes.extend_from_slice(&b64(&pixels));
    let mut first: Option<(Vec<KittyMessage>, Vec<u8>, u64)> = None;
    for slice in [0, 1, 2, 3, 5, 7, 8, 13, 64] {
        let mut r = rig();
        assert_eq!(r.apc_sliced(&bytes, slice), Flow::Continue, "slice {slice}");
        let seen = (
            messages(&r),
            r.host.store.images[0].pixels.bytes.to_vec(),
            r.host.pool.used(),
        );
        match &first {
            None => first = Some(seen),
            Some(want) => assert_eq!(&seen, want, "slice {slice}"),
        }
    }
}

#[test]
fn the_same_command_is_refused_at_the_same_byte_however_it_is_sliced() {
    let limits = GraphicsLimits::default()
        .with_loading_bytes(1_000)
        .with_in_flight_bytes(5_000);
    let mut bytes = b"a=t,f=32,s=40,v=40,i=7;".to_vec();
    bytes.extend_from_slice(&b64(&data(3_000)));
    let mut seen = Vec::new();
    for slice in [0, 1, 7, 100, 4_000] {
        let mut r = Rig::new(&limits);
        let flow = r.apc_sliced(&bytes, slice);
        seen.push((flow, messages(&r), r.host.pool.used()));
    }
    assert!(seen.windows(2).all(|w| w[0] == w[1]), "{seen:?}");
    assert_eq!(seen[0].0, Flow::AbortStream);
    assert!(matches!(seen[0].1[0], KittyMessage::NoSpace(_)));
}
