//! ReadFile and Decode requests: what is asked, what is accepted back, chains, cancel.

use miniz_oxide::deflate::compress_to_vec_zlib;
use tililix_engine::effects::{Request, RequestId};
use tililix_engine::graphics::budget::PixelBuf;
use tililix_engine::graphics::decode::{
    run, runs_on_this_thread, DecodeAnswer, DecodeError, DecodeJob, DecodeKind,
};
use tililix_engine::graphics::kernels::pixel_charge;
use tililix_engine::graphics::limits::GraphicsLimits;
use tililix_engine::graphics::request::{
    test_lease, FileAnswer, FileMedium, FileMediums, MediumRead, Step,
};
use tililix_engine::graphics::response::{InvalWhat, KittyMessage, KittyResponse, NoSpaceWhat};
use tililix_engine::graphics::rig::fakes::{b64, Loader};
use tililix_engine::graphics::rig::png::solid;
use tililix_engine::sync::atomic::Ordering;
use tililix_engine::sync::thread;

fn data(n: usize) -> Vec<u8> {
    (0..n).map(|i| (i * 7 + 1) as u8).collect()
}

fn files() -> Loader {
    let mut l = Loader::new(&GraphicsLimits::default());
    l.mediums = FileMediums::On;
    l
}

fn suspended(step: Step) -> RequestId {
    match step {
        Step::Suspended(id) => id,
        other => panic!("{other:?}"),
    }
}

fn resolved(step: Step) -> Option<KittyResponse> {
    match step {
        Step::Resolved(r) => r,
        other => panic!("{other:?}"),
    }
}

fn read_of(l: &mut Loader) -> (RequestId, MediumRead) {
    match l.requests.take().expect("a request") {
        (id, Request::ReadFile(read)) => (id, read),
        (_, other) => panic!("{other:?}"),
    }
}

fn job_of(l: &mut Loader) -> (RequestId, DecodeJob) {
    match l.requests.take().expect("a request") {
        (id, Request::Decode(job)) => (id, job),
        (_, other) => panic!("{other:?}"),
    }
}

#[test]
fn a_file_command_asks_the_host_for_exactly_its_bytes() {
    let mut l = files();
    let step = l.send("a=t,f=32,s=2,v=2,t=f,i=5,O=3,S=16", &b64(b"/tmp/pic.rgba"));
    let id = suspended(step);
    assert_eq!(l.transfers.pending(), Some(id));
    let (_, read) = read_of(&mut l);
    assert_eq!(read.medium, FileMedium::File);
    assert_eq!(&*read.path, b"/tmp/pic.rgba".as_slice());
    assert_eq!((read.offset, read.size, read.max_bytes), (3, 16, 16));
    assert_eq!(read.lease.bytes(), 16);
    assert_eq!(
        l.pool.used(),
        16,
        "the path's staging charge is gone, the read is charged"
    );
    assert!(!read.cancel.load(Ordering::Acquire));

    let mut t = files();
    t.send("a=t,f=32,s=2,v=2,t=t,i=5,o=z", &b64(b"/tmp/x"));
    let (_, read) = read_of(&mut t);
    assert_eq!(read.medium, FileMedium::TempFile);
    assert_eq!(
        read.max_bytes,
        16 + 1 + 4_096,
        "a zlib file may be a little larger than its output"
    );

    let mut p = files();
    p.send("a=t,f=100,t=f,i=5", &b64(b"/tmp/x.png"));
    assert_eq!(read_of(&mut p).1.max_bytes, 50_331_648);
}

#[test]
fn bad_paths_never_reach_the_host() {
    let mut l = files();
    for path in [&b""[..], b"a\0b"] {
        let r = resolved(l.send("a=t,f=32,s=1,v=1,t=f,i=5", &b64(path))).expect("a reply");
        assert_eq!(r.message, KittyMessage::Inval(InvalWhat::InvalidData));
    }
    let long = vec![b'a'; 4_097];
    let r = resolved(l.send("a=t,f=32,s=1,v=1,t=f,i=5", &b64(&long))).expect("a reply");
    assert_eq!(r.message, KittyMessage::Inval(InvalWhat::PathTooLong));
    assert!(l.requests.issued.is_empty());
    assert_eq!(l.pool.used(), 0);
}

#[test]
fn a_file_answer_completes_the_command_with_the_bytes_the_host_read() {
    let mut l = files();
    let id = suspended(l.send("a=t,f=32,s=2,v=2,t=f,i=5", &b64(b"/x")));
    let (_, read) = read_of(&mut l);
    let pixels = data(16);
    let step = l.answer_file(
        id,
        FileAnswer::Bytes {
            buf: pixels.clone(),
            lease: read.lease,
        },
    );
    let r = resolved(step).expect("a reply");
    assert_eq!(
        (r.id.map(|n| n.get()), r.message),
        (Some(5), KittyMessage::Ok)
    );
    assert_eq!(&*l.store.images[0].pixels.bytes, pixels.as_slice());
    assert_eq!(l.pool.used(), pixel_charge(2, 2));
    assert_eq!(l.pane.in_flight(), 0);
    assert_eq!(l.transfers.pending(), None);
}

#[test]
fn every_bad_file_answer_is_the_same_ebadf() {
    let wrong_size = |l: &mut Loader, id: RequestId, read: MediumRead| {
        let buf = data(15);
        l.answer_file(
            id,
            FileAnswer::Bytes {
                buf,
                lease: read.lease,
            },
        )
    };
    let failed =
        |l: &mut Loader, id: RequestId, _read: MediumRead| l.answer_file(id, FileAnswer::Failed);
    let foreign_lease = |l: &mut Loader, id: RequestId, _read: MediumRead| {
        l.answer_file(
            id,
            FileAnswer::Bytes {
                buf: data(16),
                lease: test_lease(16),
            },
        )
    };
    let wrong_bytes = |l: &mut Loader, id: RequestId, mut read: MediumRead| {
        let part = read.lease.split_off(4);
        drop(part);
        l.answer_file(
            id,
            FileAnswer::Bytes {
                buf: data(16),
                lease: read.lease,
            },
        )
    };
    let longer = |l: &mut Loader, id: RequestId, read: MediumRead| {
        l.answer_file(
            id,
            FileAnswer::Bytes {
                buf: data(17),
                lease: read.lease,
            },
        )
    };
    type Answer = Box<dyn Fn(&mut Loader, RequestId, MediumRead) -> Step>;
    let cases: Vec<(&str, Answer, u64)> = vec![
        ("wrong size", Box::new(wrong_size), 0),
        ("host failure", Box::new(failed), 0),
        ("foreign lease", Box::new(foreign_lease), 1),
        ("lease of another size", Box::new(wrong_bytes), 1),
        ("more than max_bytes", Box::new(longer), 1),
    ];
    for (name, answer, bad) in cases {
        let mut l = files();
        let id = suspended(l.send("a=t,f=32,s=2,v=2,t=f,i=5", &b64(b"/x")));
        let (_, read) = read_of(&mut l);
        let r = resolved(answer(&mut l, id, read)).expect(name);
        assert_eq!(r.message, KittyMessage::BadFile, "{name}");
        assert_eq!(l.transfers.stats().bad_answers, bad, "{name}");
        assert!(l.store.images.is_empty(), "{name}");
        assert_eq!(l.pool.used(), 0, "{name}");
    }
}

#[test]
fn zlib_rgba_goes_through_one_decode_request() {
    let mut l = Loader::new(&GraphicsLimits::default());
    let pixels = data(16);
    let id = suspended(l.send(
        "a=t,f=32,s=2,v=2,o=z,i=6",
        &b64(&compress_to_vec_zlib(&pixels, 6)),
    ));
    let (_, job) = job_of(&mut l);
    assert_eq!(job.kind, DecodeKind::Zlib { limit: 16 });
    assert_eq!(job.output_lease.bytes(), 16);
    let r = resolved(l.answer_decode(id, run(job))).expect("a reply");
    assert_eq!(r.message, KittyMessage::Ok);
    assert_eq!(&*l.store.images[0].pixels.bytes, pixels.as_slice());
    assert_eq!((l.pool.used(), l.pane.in_flight()), (pixel_charge(2, 2), 0));
}

#[test]
fn a_zlib_bomb_declared_as_one_pixel_fails_at_four_bytes() {
    let mut l = Loader::new(&GraphicsLimits::default());
    let bomb = compress_to_vec_zlib(&vec![0_u8; 1 << 20], 9);
    let id = suspended(l.send("a=t,f=32,s=1,v=1,o=z,i=6", &b64(&bomb)));
    let (_, job) = job_of(&mut l);
    assert_eq!(job.kind, DecodeKind::Zlib { limit: 4 });
    let r = resolved(l.answer_decode(id, run(job))).expect("a reply");
    assert_eq!(r.message, KittyMessage::Inval(InvalWhat::Decompression));
    assert_eq!(l.pool.used(), 0);
}

#[test]
fn a_zlib_stream_of_the_wrong_length_is_refused_with_its_own_message() {
    let mut l = Loader::new(&GraphicsLimits::default());
    let id = suspended(l.send(
        "a=t,f=32,s=2,v=2,o=z,i=6",
        &b64(&compress_to_vec_zlib(&data(12), 6)),
    ));
    let (_, job) = job_of(&mut l);
    let r = resolved(l.answer_decode(id, run(job))).expect("a reply");
    assert_eq!(r.message, KittyMessage::Inval(InvalWhat::ImageIncomplete));
    assert_eq!(l.pool.used(), 0);
}

#[test]
fn a_png_is_decoded_on_a_worker_from_a_header_checked_request() {
    let mut l = Loader::new(&GraphicsLimits::default());
    let png = solid(3, 2, [1, 2, 3, 4]);
    let id = suspended(l.send("a=t,f=100,i=8", &b64(&png)));
    let (_, job) = job_of(&mut l);
    assert_eq!(job.kind, DecodeKind::Png);
    assert_eq!(
        job.output_lease.bytes(),
        pixel_charge(3, 2),
        "the image's charge, from the header the engine read itself"
    );
    assert_eq!(job.input, png);
    let r = resolved(l.answer_decode(id, run(job))).expect("a reply");
    assert_eq!(r.message, KittyMessage::Ok);
    let stored = &l.store.images[0];
    assert_eq!((stored.width, stored.height), (3, 2));
    assert!(stored
        .pixels
        .bytes
        .chunks_exact(4)
        .all(|p| p == [1, 2, 3, 4]));
    assert_eq!(l.pool.used(), pixel_charge(3, 2));
}

#[test]
fn png_headers_that_cannot_be_decoded_are_refused_without_a_request() {
    let mut l = Loader::new(&GraphicsLimits::default());
    let r = resolved(l.send("a=t,f=100,i=8", &b64(&[0x42; 40]))).expect("a reply");
    assert_eq!(r.message, KittyMessage::Inval(InvalWhat::InvalidData));
    let wide = solid(10_001, 1, [0; 4]);
    let r = resolved(l.send("a=t,f=100,i=8", &b64(&wide))).expect("a reply");
    assert_eq!(
        r.message,
        KittyMessage::Inval(InvalWhat::DimensionsTooLarge)
    );
    assert!(l.requests.issued.is_empty());
    assert_eq!(l.pool.used(), 0);
}

#[test]
fn a_png_query_decodes_and_stores_nothing() {
    let mut l = Loader::new(&GraphicsLimits::default());
    let id = suspended(l.send("a=q,f=100,i=31", &b64(&solid(2, 2, [9; 4]))));
    let (_, job) = job_of(&mut l);
    let r = resolved(l.answer_decode(id, run(job))).expect("a reply");
    assert_eq!(r.message, KittyMessage::Ok);
    assert!(l.store.images.is_empty());
    assert_eq!(l.pool.used(), 0);
}

#[test]
fn file_then_zlib_then_png_resolves_one_slot() {
    let mut l = files();
    let png = solid(4, 4, [5, 6, 7, 8]);
    let id = suspended(l.send("a=t,f=100,o=z,t=f,i=9", &b64(b"/pics/a.png.z")));
    let (_, read) = read_of(&mut l);
    let file = compress_to_vec_zlib(&png, 6);
    let second = suspended(l.answer_file(
        id,
        FileAnswer::Bytes {
            buf: file,
            lease: read.lease,
        },
    ));
    let (_, job) = job_of(&mut l);
    assert_eq!(job.kind, DecodeKind::Zlib { limit: 50_331_648 });
    let third = suspended(l.answer_decode(second, run(job)));
    let (_, job) = job_of(&mut l);
    assert_eq!(job.kind, DecodeKind::Png);
    assert_eq!(job.output_lease.bytes(), pixel_charge(4, 4));
    assert!(
        l.replies.is_empty(),
        "nothing is resolved until the last link answers"
    );
    let r = resolved(l.answer_decode(third, run(job))).expect("a reply");
    assert_eq!(
        (r.id.map(|n| n.get()), r.message),
        (Some(9), KittyMessage::Ok)
    );
    assert_eq!(l.replies.len(), 1);
    assert_eq!(l.pool.used(), pixel_charge(4, 4));
    assert_eq!(l.transfers.pending(), None);
}

#[test]
fn rgb_over_the_inline_threshold_is_widened_by_the_worker() {
    let mut l = Loader::new(&GraphicsLimits::default());
    l.transfers.set_inline_widen_pixels(1);
    let rgb = data(6);
    let id = suspended(l.send("a=t,f=24,s=2,v=1,i=3", &b64(&rgb)));
    let (_, job) = job_of(&mut l);
    let r = resolved(l.answer_decode(id, run(job))).expect("a reply");
    assert_eq!(r.message, KittyMessage::Ok);
    assert_eq!(
        &*l.store.images[0].pixels.bytes,
        &[rgb[0], rgb[1], rgb[2], 255, rgb[3], rgb[4], rgb[5], 255]
    );
}

/// A pending PNG command and its job, for the answer-mutation tests.
fn pending_png(l: &mut Loader) -> (RequestId, DecodeJob) {
    let id = suspended(l.send("a=t,f=100,i=8", &b64(&solid(3, 2, [1, 2, 3, 4]))));
    let (_, job) = job_of(l);
    (id, job)
}

#[test]
fn decode_answer_with_wrong_size_or_kind_is_refused() {
    type Mutate = Box<dyn Fn(DecodeJob) -> DecodeAnswer>;
    let cases: Vec<(&str, Mutate)> = vec![
        (
            "dimensions differ from the header",
            Box::new(|job| DecodeAnswer::Pixels {
                width: 4,
                height: 2,
                buf: PixelBuf::new(vec![0; 24].into_boxed_slice(), job.output_lease).expect("fits"),
            }),
        ),
        (
            "buffer shorter than w * h * 4",
            Box::new(|job| DecodeAnswer::Pixels {
                width: 3,
                height: 2,
                buf: PixelBuf::new(vec![0; 20].into_boxed_slice(), job.output_lease).expect("fits"),
            }),
        ),
        (
            "a lease of another pool",
            Box::new(|_| DecodeAnswer::Pixels {
                width: 3,
                height: 2,
                buf: PixelBuf::new(vec![0; 24].into_boxed_slice(), test_lease(24)).expect("fits"),
            }),
        ),
        (
            "bytes for a png job",
            Box::new(|job| DecodeAnswer::Bytes {
                buf: vec![0; 24],
                lease: job.output_lease,
            }),
        ),
        (
            "cancelled but never cancelled",
            Box::new(|_| DecodeAnswer::Failed(DecodeError::Cancelled)),
        ),
    ];
    for (name, mutate) in cases {
        let mut l = Loader::new(&GraphicsLimits::default());
        let (id, job) = pending_png(&mut l);
        let r = resolved(l.answer_decode(id, mutate(job))).expect(name);
        assert_eq!(
            r.message,
            KittyMessage::Inval(InvalWhat::InvalidData),
            "{name}"
        );
        assert_eq!(l.transfers.stats().bad_answers, 1, "{name}");
        assert!(l.store.images.is_empty(), "{name}");
        assert_eq!(l.pool.used(), 0, "{name}");
    }
}

#[test]
fn a_zlib_answer_must_be_bytes_under_the_issued_lease() {
    let mut l = Loader::new(&GraphicsLimits::default());
    let id = suspended(l.send(
        "a=t,f=32,s=2,v=2,o=z,i=6",
        &b64(&compress_to_vec_zlib(&data(16), 6)),
    ));
    let (_, job) = job_of(&mut l);
    let mut lease = job.output_lease;
    drop(lease.split_off(4));
    let r = resolved(l.answer_decode(
        id,
        DecodeAnswer::Bytes {
            buf: data(16),
            lease,
        },
    ))
    .expect("a reply");
    assert_eq!(r.message, KittyMessage::Inval(InvalWhat::InvalidData));
    assert_eq!(l.transfers.stats().bad_answers, 1);
}

#[test]
fn a_pixels_answer_must_hold_the_issued_kind_of_lease_on_the_issued_screen() {
    use tililix_engine::graphics::budget::{ChargeKind, Charger, NoEvictor};
    use tililix_engine::storage::ScreenKey;

    for (name, kind, screen) in [
        ("wrong kind", ChargeKind::Upload, ScreenKey::Primary),
        (
            "wrong screen",
            ChargeKind::DecodeOutput,
            ScreenKey::Alternate,
        ),
    ] {
        let mut l = Loader::new(&GraphicsLimits::default());
        let id = suspended(l.send("a=t,f=100,i=9", &b64(&solid(3, 2, [1, 2, 3, 4]))));
        let (_, job) = job_of(&mut l);
        let issued = job.output_lease.bytes();
        // Equal in size, from this pool and pane: only the kind or the screen is off.
        let mut none = NoEvictor;
        let lease = Charger::new(&l.pool, &l.pane, screen, &mut none, None)
            .charge(issued, kind)
            .expect("fits");
        let buf = PixelBuf::new(vec![9; 24].into_boxed_slice(), lease).expect("paid");
        drop(job);
        let r = resolved(l.answer_decode(
            id,
            DecodeAnswer::Pixels {
                width: 3,
                height: 2,
                buf,
            },
        ))
        .expect("a reply");
        assert_eq!(
            r.message,
            KittyMessage::Inval(InvalWhat::InvalidData),
            "{name}"
        );
        assert_eq!(l.transfers.stats().bad_answers, 1, "{name}");
        assert!(l.store.images.is_empty(), "{name}");
        assert_eq!(l.pool.used(), 0, "{name}");
    }
}

#[test]
fn a_worker_failure_is_a_reply_not_a_stored_image() {
    for (error, want) in [
        (DecodeError::BadPng, InvalWhat::InvalidData),
        (DecodeError::TooLarge, InvalWhat::InvalidData),
        (DecodeError::Internal, InvalWhat::InvalidData),
        (DecodeError::Inflate, InvalWhat::Decompression),
    ] {
        let mut l = Loader::new(&GraphicsLimits::default());
        let (id, job) = pending_png(&mut l);
        drop(job);
        let r = resolved(l.answer_decode(id, DecodeAnswer::Failed(error))).expect("a reply");
        assert_eq!(r.message, KittyMessage::Inval(want), "{error:?}");
        assert_eq!(
            l.transfers.stats().bad_answers,
            0,
            "a genuine failure is not a bad answer"
        );
        assert_eq!(l.pool.used(), 0);
    }
}

#[test]
fn cancel_pending_resolves_with_ecanceled_and_keeps_the_job_charged() {
    let mut l = Loader::new(&GraphicsLimits::default());
    let (id, job) = pending_png(&mut l);
    let charged = l.pool.used();
    assert!(charged >= 24);
    let reply = l
        .cancel()
        .expect("something was pending")
        .expect("a visible reply");
    assert_eq!(reply.message, KittyMessage::Cancelled);
    assert!(
        job.cancel.load(Ordering::Acquire),
        "the worker is told to stop"
    );
    assert_eq!(
        l.pool.used(),
        charged,
        "cancelled-decode-stays-charged-until-the-worker-drops-it"
    );
    assert_eq!(l.transfers.pending(), None);
    assert_eq!(
        l.answer_decode(id, run(job)),
        Step::Resolved(None),
        "a late answer is ignored"
    );
    assert!(l.store.images.is_empty());
    assert_eq!(l.pool.used(), 0, "the answer's drop released the leases");
    assert_eq!(l.transfers.stats().bad_answers, 0);
}

#[test]
fn a_quiet_command_cancels_without_a_reply_and_an_idle_loader_has_nothing_to_cancel() {
    let mut l = Loader::new(&GraphicsLimits::default());
    assert_eq!(l.cancel(), None);
    l.send("a=t,f=100,i=8,q=2", &b64(&solid(3, 2, [1, 2, 3, 4])));
    assert_eq!(l.cancel(), Some(None));
}

#[test]
fn a_cancelled_file_read_keeps_its_lease_until_the_host_drops_it() {
    let mut l = files();
    suspended(l.send("a=t,f=32,s=2,v=2,t=f,i=5", &b64(b"/x")));
    let (_, read) = read_of(&mut l);
    let reply = l.cancel().expect("pending").expect("reply");
    assert_eq!(reply.message, KittyMessage::Cancelled);
    assert!(read.cancel.load(Ordering::Acquire));
    assert_eq!(l.pool.used(), 16);
    drop(read);
    assert_eq!(l.pool.used(), 0);
}

#[test]
fn a_zlib_limit_the_pool_cannot_hold_answers_enospc_and_issues_nothing() {
    let limits = GraphicsLimits::default()
        .with_pool_bytes(10_000_000)
        .with_screen_bytes(10_000_000);
    let mut l = Loader::new(&limits);
    let r = resolved(l.send(
        "a=t,f=100,o=z,i=1",
        &b64(&compress_to_vec_zlib(&solid(2, 2, [0; 4]), 6)),
    ))
    .expect("a reply");
    assert_eq!(r.message, KittyMessage::NoSpace(NoSpaceWhat::Memory));
    assert!(l.requests.issued.is_empty());
    assert_eq!(l.pool.used(), 0);
}

#[test]
fn the_loader_never_decodes_on_the_calling_thread() {
    let before = runs_on_this_thread();
    let mut l = Loader::new(&GraphicsLimits::default());
    let id = suspended(l.send("a=t,f=100,i=8", &b64(&solid(8, 8, [1, 2, 3, 4]))));
    let (_, job) = job_of(&mut l);
    let answer = thread::spawn(move || run(job)).join().expect("worker");
    assert_eq!(
        runs_on_this_thread(),
        before,
        "run was called on the worker only"
    );
    let r = resolved(l.answer_decode(id, answer)).expect("a reply");
    assert_eq!(r.message, KittyMessage::Ok);
    assert_eq!(runs_on_this_thread(), before);
}
