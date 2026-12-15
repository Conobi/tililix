//! Properties of the loader: results do not depend on how the bytes were sliced, and no
//! answer or event sequence can unbalance the ledger.

use miniz_oxide::deflate::compress_to_vec_zlib;
use proptest::prelude::*;
use tililix_engine::effects::Request;
use tililix_engine::graphics::budget::PixelBuf;
use tililix_engine::graphics::decode::{run, DecodeAnswer, DecodeError, DecodeJob, DecodeKind};
use tililix_engine::graphics::limits::GraphicsLimits;
use tililix_engine::graphics::request::{test_lease, FileMediums};
use tililix_engine::graphics::response::KittyMessage;
use tililix_engine::graphics::rig::fakes::{b64, text, Loader};
use tililix_engine::graphics::rig::png::solid;
use tililix_engine::graphics::rig::Rig;
use tililix_engine::parser::{AbortReason, Flow, StreamEvent, StreamKind, Terminator};

/// Sends `text` as `parts` chunked APCs, each fed in slices of `slice` bytes (0 = whole).
fn run_chunked(r: &mut Rig, control: &str, text: &[u8], parts: usize, slice: usize) -> Vec<Flow> {
    let quads = text.len().div_ceil(4).max(1);
    let per = quads.div_ceil(parts).max(1) * 4;
    let pieces: Vec<&[u8]> = text.chunks(per).collect();
    let last = pieces.len().saturating_sub(1);
    let mut flows = Vec::new();
    for (i, piece) in pieces.iter().enumerate() {
        let m = if i == last { 0 } else { 1 };
        let keys = if i == 0 {
            format!("{control},m={m}")
        } else {
            format!("m={m}")
        };
        let mut bytes = keys.into_bytes();
        bytes.push(b';');
        bytes.extend_from_slice(piece);
        let flow = r.apc_sliced(&bytes, slice);
        flows.push(flow);
        if flow != Flow::Continue {
            break;
        }
    }
    flows
}

fn observe(r: &Rig, flows: Vec<Flow>) -> (Vec<Flow>, Vec<String>, Vec<Vec<u8>>, u64) {
    (
        flows,
        r.replies.iter().map(text).collect(),
        r.host
            .store
            .images
            .iter()
            .map(|t| t.pixels.bytes.to_vec())
            .collect(),
        r.host.pool.used(),
    )
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(128))]

    #[test]
    fn apc_results_do_not_depend_on_slicing(
        w in 1_u32..6, h in 1_u32..6, rgb in any::<bool>(), parts in 1_usize..4,
        slice in 1_usize..40, seed in any::<u8>(), cut in 0_usize..30,
    ) {
        let bpp = if rgb { 3 } else { 4 };
        let n = (w * h) as usize * bpp;
        let mut data: Vec<u8> = (0..n).map(|i| (i as u8).wrapping_mul(31).wrapping_add(seed)).collect();
        data.truncate(n.saturating_sub(cut % 3));
        let control = format!("a=t,f={},s={w},v={h},i=5", if rgb { 24 } else { 32 });
        let text = b64(&data);
        let mut whole = Rig::new(&GraphicsLimits::default());
        let want_flows = run_chunked(&mut whole, &control, &text, parts, 0);
        let want = observe(&whole, want_flows);
        let mut sliced = Rig::new(&GraphicsLimits::default());
        let got_flows = run_chunked(&mut sliced, &control, &text, parts, slice);
        prop_assert_eq!(observe(&sliced, got_flows), want);
    }

    #[test]
    fn refusal_point_does_not_depend_on_slicing(
        loading in 500_u64..6_000, len in 0_usize..9_000, slice in 1_usize..500, zlib in any::<bool>(),
    ) {
        let limits = GraphicsLimits::default().with_loading_bytes(loading).with_in_flight_bytes(loading * 2);
        let control = format!("a=t,f=32,s=40,v=40,i=7{}", if zlib { ",o=z" } else { "" });
        let mut bytes = control.into_bytes();
        bytes.push(b';');
        bytes.extend_from_slice(&b64(&vec![0x5a; len]));
        let mut whole = Rig::new(&limits);
        let f0 = whole.apc_sliced(&bytes, 0);
        let want = (f0, whole.replies.iter().map(text).collect::<Vec<_>>(), whole.host.pool.used());
        let mut sliced = Rig::new(&limits);
        let f1 = sliced.apc_sliced(&bytes, slice);
        let got = (f1, sliced.replies.iter().map(text).collect::<Vec<_>>(), sliced.host.pool.used());
        prop_assert_eq!(got, want);
    }

    #[test]
    fn zlib_run_roundtrips_and_stops_one_byte_short(
        data in proptest::collection::vec(any::<u8>(), 1..6_000), level in 0_u8..10,
    ) {
        let make = |limit: u64| DecodeJob {
            kind: DecodeKind::Zlib { limit },
            input: compress_to_vec_zlib(&data, level),
            input_lease: test_lease(1),
            output_lease: test_lease(limit.max(1)),
            cancel: tililix_engine::sync::Arc::new(tililix_engine::sync::atomic::AtomicBool::new(false)),
        };
        match run(make(data.len() as u64)) {
            DecodeAnswer::Bytes { buf, .. } => prop_assert_eq!(buf, data.clone()),
            other => prop_assert!(false, "{other:?}"),
        }
        let short = run(make(data.len() as u64 - 1));
        prop_assert!(matches!(short, DecodeAnswer::Failed(DecodeError::Inflate)), "{short:?}");
    }
}

#[derive(Clone, Debug)]
enum Mutation {
    /// Pixels near the issued size: one of a few dimension pairs (some with the issued pixel
    /// count) and a length within one pixel of the issued one.
    Pixels {
        dims: usize,
        dlen: i8,
        foreign: bool,
    },
    Bytes {
        len: usize,
        split: u64,
    },
    Failed(u8),
    Genuine,
}

// proptest's `prop_oneof!` expands to `std::sync::Arc`, which `crate::sync` otherwise forbids.
#[allow(clippy::disallowed_types)]
fn mutation() -> impl Strategy<Value = Mutation> {
    prop_oneof![
        (0_usize..6, -1_i8..=1, any::<bool>()).prop_map(|(dims, dlen, foreign)| Mutation::Pixels {
            dims,
            dlen,
            foreign
        }),
        (0_usize..80, 0_u64..300).prop_map(|(len, split)| Mutation::Bytes { len, split }),
        (0_u8..6).prop_map(Mutation::Failed),
        Just(Mutation::Genuine),
    ]
}

fn apply(m: &Mutation, job: DecodeJob, issued: (u32, u32)) -> DecodeAnswer {
    match m {
        Mutation::Genuine => run(job),
        Mutation::Failed(code) => DecodeAnswer::Failed(match code {
            0 => DecodeError::BadPng,
            1 => DecodeError::TooLarge,
            2 => DecodeError::Unsupported,
            3 => DecodeError::Inflate,
            4 => DecodeError::Cancelled,
            _ => DecodeError::Internal,
        }),
        Mutation::Pixels {
            dims,
            dlen,
            foreign,
        } => {
            let (iw, ih) = issued;
            let (w, h) = [
                (iw, ih),
                (ih, iw),
                (iw * ih, 1),
                (1, iw * ih),
                (iw + 1, ih),
                (iw, ih + 1),
            ][*dims];
            let len = ((iw * ih) as usize * 4).saturating_add_signed(isize::from(*dlen) * 4);
            let lease = if *foreign {
                test_lease((len as u64).max(1))
            } else {
                job.output_lease
            };
            match PixelBuf::new(vec![0; len].into_boxed_slice(), lease) {
                Ok(buf) => DecodeAnswer::Pixels {
                    width: w,
                    height: h,
                    buf,
                },
                Err(_) => DecodeAnswer::Failed(DecodeError::Internal),
            }
        }
        Mutation::Bytes { len, split } => {
            let mut lease = job.output_lease;
            drop(lease.split_off(*split));
            DecodeAnswer::Bytes {
                buf: vec![0; *len],
                lease,
            }
        }
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(256))]

    #[test]
    fn no_answer_unbalances_the_ledger(m in mutation(), png in any::<bool>()) {
        let mut l = Loader::new(&GraphicsLimits::default());
        let step = if png {
            l.send("a=t,f=100,i=8", &b64(&solid(3, 2, [1, 2, 3, 4])))
        } else {
            l.send("a=t,f=32,s=2,v=2,o=z,i=8", &b64(&compress_to_vec_zlib(&[7; 16], 6)))
        };
        let tililix_engine::graphics::request::Step::Suspended(id) = step else {
            return Err(TestCaseError::fail("not suspended"));
        };
        let (_, Request::Decode(job)) = l.requests.take().expect("request") else {
            return Err(TestCaseError::fail("not a decode"));
        };
        let issued = if png { (3, 2) } else { (2, 2) };
        let answer = apply(&m, job, issued);
        l.answer_decode(id, answer);
        prop_assert_eq!(l.replies.len(), 1, "exactly one reply");
        prop_assert_eq!(l.transfers.pending(), None);
        let stored: u64 = l.store.images.iter().map(|t| t.pixels.lease_bytes()).sum();
        prop_assert_eq!(l.pool.used(), stored, "only what was stored stays charged");
        prop_assert_eq!(l.pool.accounting_errors(), 0);
        prop_assert_eq!(l.pane.in_flight(), 0);
        if l.store.images.is_empty() {
            prop_assert!(l.replies[0].message != KittyMessage::Ok);
        } else {
            let t = &l.store.images[0];
            prop_assert_eq!((t.width, t.height), issued, "the stored size is the issued size");
            prop_assert_eq!(t.pixels.bytes.len() as u64, u64::from(t.width) * u64::from(t.height) * 4);
        }
    }
}

const FRAGMENTS: &[&str] = &[
    "a=t",
    "a=T",
    "a=q",
    "a=d",
    "a=f",
    "f=32",
    "f=24",
    "f=100",
    "f=7",
    "s=2",
    "s=0",
    "s=99999",
    "v=2",
    "o=z",
    "o=q",
    "t=f",
    "t=t",
    "t=s",
    "m=1",
    "m=0",
    "i=3",
    "I=4",
    "p=1",
    "q=1",
    "q=2",
    ",",
    ";",
    "=",
    "AAAA",
    "AA==",
    "!!!!",
    "AAAAAAAAAAAAAAAA",
    "/tmp/x",
    "\0",
];

fn event_bytes() -> impl Strategy<Value = Vec<u8>> {
    proptest::collection::vec(proptest::sample::select(FRAGMENTS), 0..14)
        .prop_map(|parts| parts.concat().into_bytes())
}

#[derive(Clone, Debug)]
enum Ev {
    Begin,
    Data(Vec<u8>),
    End,
    Abort(bool),
}

// proptest's `prop_oneof!` expands to `std::sync::Arc`, which `crate::sync` otherwise forbids.
#[allow(clippy::disallowed_types)]
fn event() -> impl Strategy<Value = Ev> {
    prop_oneof![
        Just(Ev::Begin),
        event_bytes().prop_map(Ev::Data),
        Just(Ev::End),
        any::<bool>().prop_map(Ev::Abort),
    ]
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(256))]

    #[test]
    fn arbitrary_event_streams_never_unbalance_the_ledger(
        events in proptest::collection::vec(event(), 0..24), files in any::<bool>(),
    ) {
        let limits = GraphicsLimits::default().with_loading_bytes(2_000).with_in_flight_bytes(4_000);
        let mut r = Rig::new(&limits);
        r.host.mediums = if files { FileMediums::On } else { FileMediums::Off };
        for ev in &events {
            let flow = match ev {
                Ev::Begin => r.event(StreamEvent::Begin(StreamKind::ApcKitty)),
                Ev::Data(bytes) if !bytes.is_empty() => r.event(StreamEvent::Data(bytes)),
                Ev::Data(_) => Flow::Continue,
                Ev::End => r.event(StreamEvent::End(Terminator::St)),
                Ev::Abort(over) => r.event(StreamEvent::Abort(if *over {
                    AbortReason::OverBudget
                } else {
                    AbortReason::Cancelled
                })),
            };
            prop_assert!(r.host.pool.used() <= limits.pool_bytes());
            if flow == Flow::Stop {
                r.host.transfers.cancel_pending();
                r.requests.issued.clear();
            }
        }
        r.streams.reset();
        r.host.transfers.reset();
        r.requests.issued.clear();
        r.host.store.images.clear();
        prop_assert_eq!(r.host.pool.used(), 0);
        prop_assert_eq!(r.host.pane.in_flight(), 0);
        prop_assert_eq!(r.host.pool.accounting_errors(), 0);
    }
}
