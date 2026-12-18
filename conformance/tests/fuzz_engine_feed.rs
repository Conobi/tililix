//! Fuzz targets for the engine front end (structure-aware: token lists become sequences).
//!
//! Run as a plain test: `cargo test --release --manifest-path conformance/Cargo.toml --test fuzz_engine_feed`.
//! Coverage-guided: `cargo bolero test fuzz_engine_feed::<name> --engine libfuzzer` (clang).
//! AFL++: the same targets with `--engine afl` (needs `cargo install cargo-afl`).

mod fuzz_support;

use fuzz_support::{bytes_of, Token};
use tililix_engine::clipboard::{ClipboardPolicy, ReadPolicy};
use tililix_engine::effects::{
    Answer, ClipboardContents, DrainBudget, Effects, RequestId, REPLY_QUEUE_CAP,
};
use tililix_engine::engine::{Engine, EngineConfig, Fed};
use tililix_engine::storage::Size;

/// The fixed table hash seed of this file's engines.
const SEED: std::num::NonZeroU64 = std::num::NonZeroU64::MIN;

fn engine() -> Engine {
    let mut cfg = EngineConfig::new(Size { rows: 8, cols: 20 }, SEED);
    cfg.clipboard = ClipboardPolicy {
        write: true,
        read: ReadPolicy::Ask,
    };
    Engine::with_config(cfg).expect("engine")
}

/// What a host sees, in a form two runs can be compared in.
#[derive(Debug, PartialEq, Eq)]
struct Seen {
    replies: Vec<u8>,
    effects: String,
    sync: bool,
    outstanding: usize,
    stats: String,
}

fn run(bytes: &[u8], cuts: &[usize]) -> Seen {
    let (mut e, mut fx) = (engine(), Effects::new(DrainBudget::DEFAULT));
    let mut at = 0;
    for &cut in cuts.iter().chain(std::iter::once(&bytes.len())) {
        let end = at.max(cut.min(bytes.len()));
        let f = e.feed(&bytes[at..end], &mut fx);
        assert_eq!(
            f,
            Fed {
                consumed: end - at,
                suspended: None
            },
            "no stand-in request suspends"
        );
        at = end;
    }
    // Answers come after the whole input in both runs: a time-dependent answer changes how many
    // reads are unresolved when the ninth arrives, which a split must not be asked to preserve.
    let ids: Vec<_> = e.outstanding().collect();
    for (i, id) in ids.into_iter().enumerate() {
        if i % 3 == 2 {
            e.cancel(id, &mut fx);
        } else {
            e.answer(
                id,
                Answer::Clipboard(Some(ClipboardContents::new(
                    format!("body {i}").into_bytes(),
                ))),
                &mut fx,
            );
        }
    }
    assert!(e.replies().map(<[u8]>::len).sum::<usize>() <= REPLY_QUEUE_CAP + 8 * (8 << 20));
    Seen {
        replies: e.replies().flatten().copied().collect(),
        effects: format!("{:?}", fx.drain().collect::<Vec<_>>()),
        sync: e.sync_output(),
        outstanding: e.outstanding().count(),
        stats: format!(
            "{:?} {:?}",
            e.parser_stats().chunk_invariant(),
            e.decode_stats()
        ),
    }
}

#[test]
fn feed_is_split_independent_and_bounded() {
    bolero::check!()
        .with_type::<(Vec<Token>, Vec<u8>)>()
        .for_each(|(tokens, cuts)| {
            let bytes = bytes_of(tokens);
            let mut cuts: Vec<usize> = cuts.iter().map(|c| usize::from(*c) * 3).collect();
            cuts.sort_unstable();
            assert_eq!(run(&bytes, &cuts), run(&bytes, &[]));
        });
}

#[test]
fn hostile_host_operations_never_break_the_engine() {
    bolero::check!()
        .with_type::<Vec<(u8, u16, Vec<u8>)>>()
        .for_each(|ops| {
            let (mut e, mut fx) = (engine(), Effects::new(DrainBudget::DEFAULT));
            for (op, n, payload) in ops {
                match op % 8 {
                    0 | 1 => {
                        let token = (payload.first().copied().unwrap_or(0), payload.clone());
                        e.feed(&bytes_of(&[token]), &mut fx);
                    }
                    2 => {
                        e.answer(RequestId(u64::from(*n)), Answer::Clipboard(None), &mut fx);
                    }
                    3 => {
                        e.cancel(RequestId(u64::from(*n)), &mut fx);
                    }
                    4 => e.cancel_all(&mut fx),
                    5 => e.reset(&mut fx),
                    6 => e.sync_timeout(&mut fx),
                    _ => {
                        let m: usize = e.replies().map(<[u8]>::len).sum();
                        e.consume_replies(usize::from(*n).min(m));
                    }
                }
                assert!(e.outstanding().count() <= 8);
                assert!(e.reply_queue().queued_bytes() <= REPLY_QUEUE_CAP + 8 * 32 + 8 * (8 << 20));
                fx.clear();
            }
        });
}
