//! `decode::run` for zlib and RGB widening: bounds, cancel, leases.

use miniz_oxide::deflate::compress_to_vec_zlib;
use tililix_engine::graphics::budget::{
    ChargeKind, Charger, GraphicsPool, Lease, NoEvictor, PaneShare,
};
use tililix_engine::graphics::decode::{
    run, DecodeAnswer, DecodeError, DecodeJob, DecodeKind, MAX_PIXELS, MAX_SIDE,
};
use tililix_engine::graphics::limits::GraphicsLimits;
use tililix_engine::storage::ScreenKey;
use tililix_engine::sync::atomic::{AtomicBool, Ordering};
use tililix_engine::sync::Arc;

/// One pool and pane, so a test can read what is still charged after a job is gone.
struct Budget {
    pool: Arc<GraphicsPool>,
    pane: Arc<PaneShare>,
}

impl Budget {
    fn new() -> Budget {
        let limits = GraphicsLimits::default();
        Budget {
            pool: GraphicsPool::new(limits.pool_bytes()),
            pane: PaneShare::new(&limits),
        }
    }

    fn lease(&self, bytes: u64) -> Lease {
        let mut none = NoEvictor;
        Charger::new(&self.pool, &self.pane, ScreenKey::Primary, &mut none, None)
            .charge(bytes, ChargeKind::DecodeOutput)
            .expect("fits")
    }

    fn job(&self, kind: DecodeKind, input: Vec<u8>, out_bytes: u64) -> DecodeJob {
        DecodeJob {
            kind,
            input_lease: self.lease(input.len() as u64),
            input,
            output_lease: self.lease(out_bytes),
            cancel: Arc::new(AtomicBool::new(false)),
        }
    }
}

fn pattern(n: usize) -> Vec<u8> {
    (0..n)
        .map(|i| (i.wrapping_mul(31) ^ (i >> 7)) as u8)
        .collect()
}

#[test]
fn zlib_inflates_to_exactly_the_input_bytes() {
    let budget = Budget::new();
    let data = pattern(300_000);
    let job = budget.job(
        DecodeKind::Zlib {
            limit: data.len() as u64,
        },
        compress_to_vec_zlib(&data, 6),
        data.len() as u64,
    );
    match run(job) {
        DecodeAnswer::Bytes { buf, lease } => {
            assert_eq!(buf, data);
            assert_eq!(
                lease.bytes(),
                data.len() as u64,
                "the output lease comes back"
            );
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn zlib_bomb_stops_at_the_expected_size() {
    let budget = Budget::new();
    let bomb = compress_to_vec_zlib(&vec![0_u8; 8 * 1024 * 1024], 9);
    assert!(bomb.len() < 20_000, "the bomb is small: {}", bomb.len());
    let job = budget.job(DecodeKind::Zlib { limit: 4 }, bomb, 4);
    assert!(matches!(
        run(job),
        DecodeAnswer::Failed(DecodeError::Inflate)
    ));
    assert_eq!(
        budget.pool.used(),
        0,
        "everything is released when the worker is done"
    );
}

#[test]
fn zlib_output_shorter_than_the_limit_is_returned_as_it_is() {
    let budget = Budget::new();
    let data = pattern(1_000);
    let job = budget.job(
        DecodeKind::Zlib { limit: 4_000 },
        compress_to_vec_zlib(&data, 6),
        4_000,
    );
    match run(job) {
        DecodeAnswer::Bytes { buf, .. } => {
            assert_eq!(buf, data, "the engine judges the length");
            assert_eq!(
                buf.capacity(),
                buf.len(),
                "the worker trims the buffer, so the engine never reallocates under the lock"
            );
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn zlib_refuses_garbage_truncation_and_a_bad_checksum() {
    let budget = Budget::new();
    let data = pattern(50_000);
    let good = compress_to_vec_zlib(&data, 6);
    let mut cases: Vec<(&str, Vec<u8>)> = vec![
        ("garbage", vec![0xFF; 64]),
        ("empty", Vec::new()),
        ("truncated", good[..good.len() / 2].to_vec()),
    ];
    let mut bad_adler = good.clone();
    let last = bad_adler.len() - 1;
    bad_adler[last] ^= 0x55;
    cases.push(("adler", bad_adler));
    for (name, input) in cases {
        let job = budget.job(DecodeKind::Zlib { limit: 60_000 }, input, 60_000);
        assert!(
            matches!(run(job), DecodeAnswer::Failed(DecodeError::Inflate)),
            "{name}"
        );
    }
    assert_eq!(budget.pool.used(), 0);
}

#[test]
fn a_job_whose_lease_does_not_cover_its_limit_is_refused_before_any_allocation() {
    let budget = Budget::new();
    let job = budget.job(
        DecodeKind::Zlib { limit: 1_000_000 },
        compress_to_vec_zlib(&[1], 6),
        10,
    );
    assert!(matches!(
        run(job),
        DecodeAnswer::Failed(DecodeError::TooLarge)
    ));
}

#[test]
fn a_cancelled_job_does_nothing_and_releases_both_leases() {
    let budget = Budget::new();
    let job = budget.job(
        DecodeKind::Zlib { limit: 100 },
        compress_to_vec_zlib(&[7; 100], 6),
        100,
    );
    job.cancel.store(true, Ordering::Release);
    assert!(budget.pool.used() >= 100, "charged while the job exists");
    assert!(matches!(
        run(job),
        DecodeAnswer::Failed(DecodeError::Cancelled)
    ));
    assert_eq!(budget.pool.used(), 0);
}

#[test]
fn the_input_lease_is_released_when_the_worker_returns_the_answer() {
    let budget = Budget::new();
    let data = pattern(10_000);
    let job = budget.job(
        DecodeKind::Zlib {
            limit: data.len() as u64,
        },
        compress_to_vec_zlib(&data, 6),
        data.len() as u64,
    );
    let answer = run(job);
    assert_eq!(
        budget.pool.used(),
        data.len() as u64,
        "only the output is still charged"
    );
    drop(answer);
    assert_eq!(budget.pool.used(), 0);
}

#[test]
fn widening_rgb_adds_an_opaque_alpha_to_every_pixel() {
    let budget = Budget::new();
    let rgb: Vec<u8> = (0..3 * 6 * 5).map(|i| i as u8).collect();
    let job = budget.job(
        DecodeKind::WidenRgb {
            width: 6,
            height: 5,
        },
        rgb.clone(),
        6 * 5 * 4,
    );
    match run(job) {
        DecodeAnswer::Pixels { width, height, buf } => {
            assert_eq!((width, height), (6, 5));
            for (i, px) in buf.bytes.chunks_exact(4).enumerate() {
                assert_eq!(&px[..3], &rgb[i * 3..i * 3 + 3]);
                assert_eq!(px[3], 255);
            }
            assert_eq!(buf.lease_bytes(), 6 * 5 * 4);
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn widening_refuses_a_wrong_input_length_and_a_short_lease_and_a_huge_size() {
    let budget = Budget::new();
    let kind = DecodeKind::WidenRgb {
        width: 2,
        height: 2,
    };
    let wrong = budget.job(kind, vec![0; 11], 16);
    assert!(matches!(
        run(wrong),
        DecodeAnswer::Failed(DecodeError::Internal)
    ));
    let short = budget.job(kind, vec![0; 12], 15);
    assert!(matches!(
        run(short),
        DecodeAnswer::Failed(DecodeError::TooLarge)
    ));
    let huge = budget.job(
        DecodeKind::WidenRgb {
            width: u32::MAX,
            height: u32::MAX,
        },
        vec![],
        16,
    );
    assert!(matches!(
        run(huge),
        DecodeAnswer::Failed(DecodeError::TooLarge)
    ));
    let zero = budget.job(
        DecodeKind::WidenRgb {
            width: 0,
            height: 4,
        },
        vec![],
        16,
    );
    assert!(matches!(
        run(zero),
        DecodeAnswer::Failed(DecodeError::TooLarge)
    ));
    assert_eq!(budget.pool.used(), 0);
}

#[test]
fn the_decoder_constants_are_the_limits_table() {
    let limits = GraphicsLimits::default();
    assert_eq!(MAX_SIDE, limits.image_side());
    assert_eq!(MAX_PIXELS, limits.image_pixels());
}
