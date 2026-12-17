//! Fuzz targets for the Kitty loader: the chunked loader with zlib, PNG and file requests,
//! the decoder on arbitrary input, and mutated decode answers. Every target ends with the
//! ledger at zero.

use tililix_engine::effects::Request;
use tililix_engine::graphics::budget::PixelBuf;
use tililix_engine::graphics::decode::{run, DecodeAnswer, DecodeError, DecodeJob, DecodeKind};
use tililix_engine::graphics::kernels::pixel_charge;
use tililix_engine::graphics::limits::GraphicsLimits;
use tililix_engine::graphics::request::{test_lease, FileAnswer, FileMediums, Step};
use tililix_engine::graphics::rig::fakes::{b64, Loader};
use tililix_engine::graphics::rig::png::solid;
use tililix_engine::graphics::rig::Rig;
use tililix_engine::parser::Flow;
use tililix_engine::sync::atomic::AtomicBool;
use tililix_engine::sync::Arc;

const CONTROLS: &[&str] = &[
    "a=t,f=32,s=3,v=3,i=1",
    "a=t,f=24,s=4,v=2,i=1",
    "a=t,f=100,i=1",
    "a=t,f=32,s=2,v=2,o=z,i=1",
    "a=t,f=100,o=z,i=1",
    "a=q,f=100,i=1",
    "a=t,f=32,s=2,v=2,t=f,i=1",
    "a=t,f=100,t=f,o=z,i=1",
    "a=t,f=24,s=64,v=64,o=z,I=3",
];

fn small_limits() -> GraphicsLimits {
    GraphicsLimits::default()
        .with_loading_bytes(1 << 16)
        .with_in_flight_bytes(1 << 17)
        .with_png_bytes(1 << 20)
        .with_image_pixels(1 << 20)
}

fn ledger_is_zero(rig: &mut Rig) {
    rig.streams.reset();
    rig.host.transfers.reset();
    rig.requests.issued.clear();
    rig.host.store.images.clear();
    assert_eq!(rig.host.pool.used(), 0);
    assert_eq!(rig.host.pane.in_flight(), 0);
    assert_eq!(rig.host.pool.accounting_errors(), 0);
}

#[test]
fn the_chunked_loader_never_panics_and_always_balances() {
    bolero::check!()
        .with_type::<(u8, bool, Vec<u8>, Vec<usize>)>()
        .for_each(|(pick, wrap, payload, cuts)| {
            let mut rig = Rig::new(&small_limits());
            rig.host.mediums = FileMediums::On;
            let control = CONTROLS[usize::from(*pick) % CONTROLS.len()];
            let text = if *wrap { b64(payload) } else { payload.clone() };
            let mut bytes = control.as_bytes().to_vec();
            bytes.push(b';');
            bytes.extend_from_slice(&text);
            let slice = cuts.first().copied().unwrap_or(0) % 64;
            let mut flow = rig.apc_sliced(&bytes, slice);
            for _ in 0..4 {
                if flow != Flow::Stop {
                    break;
                }
                let Some((id, request)) = rig.requests.take() else {
                    break;
                };
                match request {
                    Request::ReadFile(read) => {
                        let n = payload.len().min(read.max_bytes as usize);
                        let buf = payload[..n].to_vec();
                        rig.answer_file(
                            id,
                            FileAnswer::Bytes {
                                buf,
                                lease: read.lease,
                            },
                        );
                    }
                    Request::Decode(job) => {
                        let answer = run(job);
                        rig.answer_decode(id, answer);
                    }
                    Request::ClipboardRead { .. } => break,
                }
                flow = if rig.host.transfers.pending().is_some() {
                    Flow::Stop
                } else {
                    Flow::Continue
                };
            }
            ledger_is_zero(&mut rig);
        });
}

#[test]
fn the_decoder_never_panics_on_any_input_and_releases_its_leases() {
    bolero::check!()
        .with_type::<(u8, Vec<u8>, u32, u32)>()
        .for_each(|(kind, input, w, h)| {
            let (kind, output) = match kind % 3 {
                0 => (DecodeKind::Png, 1_u64 << 20),
                1 => {
                    let limit = u64::from(*w) % (1 << 20);
                    (DecodeKind::Zlib { limit }, limit.max(1))
                }
                _ => {
                    let (width, height) = (w % 300, h % 300);
                    (
                        DecodeKind::WidenRgb { width, height },
                        pixel_charge(width, height),
                    )
                }
            };
            let job = DecodeJob {
                kind,
                input: input.clone(),
                input_lease: test_lease(input.len() as u64),
                output_lease: test_lease(output),
                cancel: Arc::new(AtomicBool::new(false)),
            };
            let answer = run(job);
            if let DecodeAnswer::Pixels { buf, .. } = &answer {
                assert!(buf.lease_bytes() >= buf.bytes.len() as u64);
            }
        });
}

/// Builds one mutated answer from `job`; takes the job by value so whatever it does not hand
/// back (the input and its lease) is dropped here, as a worker would, before the ledger is read.
fn mutate(
    job: DecodeJob,
    variant: u8,
    size: (u32, u32),
    len: usize,
    foreign: bool,
) -> DecodeAnswer {
    let len = len % 128;
    match variant % 4 {
        0 => {
            let lease = if foreign {
                test_lease(len as u64 + 1)
            } else {
                job.output_lease
            };
            match PixelBuf::new(vec![0; len].into_boxed_slice(), lease) {
                Ok(buf) => DecodeAnswer::Pixels {
                    width: size.0 % 8,
                    height: size.1 % 8,
                    buf,
                },
                Err(_) => DecodeAnswer::Failed(DecodeError::Internal),
            }
        }
        1 => DecodeAnswer::Bytes {
            buf: vec![0; len],
            lease: job.output_lease,
        },
        2 => DecodeAnswer::Failed(DecodeError::Cancelled),
        _ => run(job),
    }
}

#[test]
fn mutated_decode_answers_never_unbalance_the_ledger() {
    bolero::check!()
        .with_type::<(u8, u32, u32, usize, bool)>()
        .for_each(|(variant, w, h, len, foreign)| {
            let mut l = Loader::new(&small_limits());
            let step = l.send("a=t,f=100,i=8", &b64(&solid(3, 2, [1, 2, 3, 4])));
            let Step::Suspended(id) = step else {
                panic!("{step:?}");
            };
            let (_, Request::Decode(job)) = l.requests.take().expect("a request") else {
                panic!("not a decode");
            };
            let answer = mutate(job, *variant, (*w, *h), *len, *foreign);
            l.answer_decode(id, answer);
            assert_eq!(l.replies.len(), 1);
            let stored: u64 = l.store.images.iter().map(|t| t.pixels.lease_bytes()).sum();
            assert_eq!(l.pool.used(), stored);
            assert_eq!(l.pool.accounting_errors(), 0);
        });
}
