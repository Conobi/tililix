//! Fuzz targets for the engine front end (structure-aware: token lists become sequences).
//!
//! Run as a plain test: `cargo test --release --manifest-path conformance/Cargo.toml --test fuzz_engine_feed`.
//! Coverage-guided: `cargo bolero test fuzz_engine_feed::<name> --engine libfuzzer` (clang).
//! AFL++: the same targets with `--engine afl` (needs `cargo install cargo-afl`).

use tililix_engine::clipboard::{ClipboardPolicy, ReadPolicy};
use tililix_engine::effects::{
    Answer, ClipboardContents, DrainBudget, Effects, RequestId, REPLY_QUEUE_CAP,
};
use tililix_engine::engine::{Engine, EngineConfig, Fed};
use tililix_engine::storage::Size;

/// The fixed table hash seed of this file's engines.
const SEED: std::num::NonZeroU64 = std::num::NonZeroU64::MIN;

/// One token: a kind byte and a payload that shapes it.
type Token = (u8, Vec<u8>);

fn engine() -> Engine {
    let mut cfg = EngineConfig::new(Size { rows: 8, cols: 20 }, SEED);
    cfg.clipboard = ClipboardPolicy {
        write: true,
        read: ReadPolicy::Ask,
    };
    Engine::with_config(cfg).expect("engine")
}

/// Tokens to bytes: text, CSI (final from a small set), OSC with the interesting numbers, OSC 52
/// reads and writes, DCS, APC, mode 2026, RIS, interrupts (CAN, SUB, ESC, a C1 scalar) and raw bytes.
fn bytes_of(tokens: &[Token]) -> Vec<u8> {
    const FINALS: &[u8] = b"mHJKcnhltqrsu@ABCDLMPSTX";
    const OSCS: &[&str] = &[
        "0", "2", "4", "7", "8", "9", "10", "11", "12", "52", "104", "133", "777", "1337", "5522",
    ];
    let mut out = Vec::new();
    for (kind, p) in tokens {
        let tail = |n: usize| {
            p.iter()
                .skip(n)
                .copied()
                .filter(|b| *b != 0x1b)
                .collect::<Vec<u8>>()
        };
        let first = usize::from(p.first().copied().unwrap_or(0));
        match kind % 12 {
            0 => out.extend(tail(0).into_iter().filter(|b| (0x20..0x7f).contains(b))),
            1 => {
                out.extend_from_slice(b"\x1b[");
                for b in tail(1).iter().take(24) {
                    out.push(b"0123456789;:?>"[usize::from(*b) % 14]);
                }
                out.push(FINALS[first % FINALS.len()]);
            }
            2 => {
                out.extend_from_slice(b"\x1b]");
                out.extend_from_slice(OSCS[first % OSCS.len()].as_bytes());
                out.push(b';');
                out.extend(tail(1).into_iter().take(64));
                out.extend_from_slice(if p.len() % 2 == 0 { b"\x07" } else { b"\x1b\\" });
            }
            3 => out.extend_from_slice(b"\x1b]52;c;?\x07"),
            4 => out.extend_from_slice(b"\x1b]52;c;aGk=\x07"),
            5 => {
                out.extend_from_slice(b"\x1bP$q");
                out.extend(tail(0).into_iter().take(8));
                out.extend_from_slice(b"\x1b\\");
            }
            6 => {
                out.extend_from_slice(b"\x1b_Ga=q,i=1;");
                out.extend(tail(0).into_iter().take(64));
                out.extend_from_slice(b"\x1b\\");
            }
            7 => out.extend_from_slice(if first % 2 == 0 {
                b"\x1b[?2026h"
            } else {
                b"\x1b[?2026l"
            }),
            8 => out.extend_from_slice(b"\x1bc"),
            9 => out.extend_from_slice(
                [&b"\x18"[..], b"\x1a", b"\x1b", b"\xC2\x9B", b"\x9B"][first % 5],
            ),
            10 => out.extend_from_slice(b"\x1b[c"),
            _ => out.extend(&tail(0)),
        }
    }
    out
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
