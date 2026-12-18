//! Chunk independence, stop exactness, the fast path against the reference: exhaustive classes, properties
//! and a fuzz body. The exhaustive filters are heavy: run them with `--release`.

use proptest::prelude::*;

use super::{run_chunks, Rec};
use crate::parser::reference::{self, normalise, Ev};
use crate::parser::{AbortReason, ParserN, ValidatedLimits};

/// Whole-input run, reference agreement, then every split in `splits` must reproduce it exactly.
fn check_whole<const P: usize>(bytes: &[u8], splits: &[Vec<usize>], lim: &ValidatedLimits) {
    let (events, whole) = run_chunks::<P>(&[bytes], lim);
    let whole_events = normalise(events);
    let (ref_events, reference) = reference::run::<P>(bytes, lim.get());
    assert_eq!(
        whole_events,
        normalise(ref_events),
        "reference {bytes:02x?}"
    );
    assert_eq!(
        whole.stats().chunk_invariant(),
        reference.stats.chunk_invariant(),
        "{bytes:02x?}"
    );
    for cuts in splits {
        let mut at = 0;
        let mut chunks: Vec<&[u8]> = Vec::new();
        for &cut in cuts {
            let cut = cut.min(bytes.len()).max(at);
            chunks.push(&bytes[at..cut]);
            at = cut;
        }
        chunks.push(&bytes[at..]);
        let (events, parser) = run_chunks::<P>(&chunks, lim);
        assert_eq!(
            normalise(events),
            whole_events,
            "{bytes:02x?} cuts {cuts:?}"
        );
        assert_eq!(parser, whole, "{bytes:02x?} cuts {cuts:?}");
        assert_eq!(
            parser.stats().chunk_invariant(),
            whole.stats().chunk_invariant(),
            "{bytes:02x?} cuts {cuts:?}"
        );
    }
}

fn all_splits(len: usize) -> Vec<Vec<usize>> {
    let mut splits: Vec<Vec<usize>> = (1..len).map(|i| vec![i]).collect();
    for i in 1..len {
        for j in (i + 1)..len {
            splits.push(vec![i, j]);
        }
    }
    splits
}

fn sampled_splits(len: usize, seed: usize) -> Vec<Vec<usize>> {
    let mut splits: Vec<Vec<usize>> = (1..len).map(|i| vec![i]).collect();
    let mut x = seed.wrapping_mul(0x9E37_79B9).wrapping_add(1);
    for _ in 0..4 {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        if len > 2 {
            let i = 1 + x % (len - 1);
            let j = 1 + (x / 31) % (len - 1);
            splits.push(vec![i.min(j), i.max(j)]);
        }
    }
    splits
}

fn for_each_string(alphabet: &[u8], max_len: usize, f: &mut dyn FnMut(&[u8])) {
    for len in 1..=max_len {
        let mut idx = vec![0usize; len];
        loop {
            let bytes: Vec<u8> = idx.iter().map(|&i| alphabet[i]).collect();
            f(&bytes);
            let mut pos = len;
            loop {
                if pos == 0 {
                    break;
                }
                pos -= 1;
                idx[pos] += 1;
                if idx[pos] < alphabet.len() {
                    break;
                }
                idx[pos] = 0;
            }
            if idx.iter().all(|&i| i == 0) {
                break;
            }
        }
    }
}

const GENERAL: [u8; 23] = [
    b'0', b'5', b';', b':', b'?', b' ', b'm', b'q', b'[', b']', b'P', b'_', b'G', b'\\', 0x1b,
    0x07, 0x18, 0x0a, b'a', 0xC3, 0xA9, 0x9B, 0x7F,
];

#[test]
fn chunk_independence_class_exhaustive() {
    let lim = ValidatedLimits::tiny();
    let mut count = 0u64;
    for_each_string(&GENERAL, 4, &mut |bytes| {
        check_whole::<3>(bytes, &all_splits(bytes.len()), &lim);
        count += 1;
    });
    assert!(count > 290_000, "{count} strings");
}

#[test]
#[ignore = "release job: about 2M strings"]
fn chunk_independence_params_exhaustive() {
    let lim = ValidatedLimits::tiny();
    let mut seed = 0usize;
    for_each_string(&[b'1', b';', b':', b'm', 0x18], 9, &mut |bytes| {
        seed += 1;
        let mut input = b"\x1b[".to_vec();
        input.extend_from_slice(bytes);
        check_whole::<3>(&input, &sampled_splits(input.len(), seed), &lim);
    });
}

#[test]
#[ignore = "release job: about 2M strings"]
fn chunk_independence_strings_exhaustive() {
    let lim = ValidatedLimits::tiny();
    let mut seed = 0usize;
    for_each_string(
        &[0x1b, b']', b'0', b';', b'a', 0x07, b'\\', 0x18],
        7,
        &mut |bytes| {
            seed += 1;
            check_whole::<3>(bytes, &sampled_splits(bytes.len(), seed), &lim);
        },
    );
}

/// Stop at every event: what `feed` returns must continue exactly, and the stopped parser must equal one
/// that saw only the consumed bytes (except for the two lookahead events documented on `Flow::Stop`).
fn check_stops(bytes: &[u8], lim: &ValidatedLimits) {
    let (raw, whole) = run_chunks::<3>(&[bytes], lim);
    let whole_events = normalise(raw.clone());
    for k in 0..raw.len() {
        let mut parser = ParserN::<3>::new();
        let mut first = Rec::stopping_at(k);
        let n = parser.feed(bytes, lim, &mut first);
        assert!(n <= bytes.len(), "{bytes:02x?} stop {k}");
        assert!(
            first.events.len() > k && first.events.len() <= k + 2,
            "{bytes:02x?} stop {k}: {} events",
            first.events.len()
        );
        assert_eq!(
            first.events[..],
            raw[..first.events.len()],
            "{bytes:02x?} stop {k}"
        );
        let after_first = parser.clone();
        let mut second = Rec::default();
        assert_eq!(parser.feed(&bytes[n..], lim, &mut second), bytes.len() - n);
        let mut all = first.events.clone();
        all.extend(second.events);
        assert_eq!(normalise(all), whole_events, "{bytes:02x?} stop {k}");
        assert_eq!(parser, whole, "{bytes:02x?} stop {k}");
        let lookahead = match first.events.last() {
            Some(Ev::Abort(AbortReason::Cancelled)) => true,
            Some(Ev::Text(t)) => t == "\u{FFFD}",
            _ => false,
        };
        if !lookahead {
            let (truncated_events, truncated) = run_chunks::<3>(&[&bytes[..n]], lim);
            assert_eq!(
                normalise(truncated_events),
                normalise(first.events.clone()),
                "{bytes:02x?} stop {k} n {n}"
            );
            assert_eq!(truncated, after_first, "{bytes:02x?} stop {k} n {n}");
        }
    }
}

#[test]
fn stop_exactness_every_event_index() {
    let lim = ValidatedLimits::tiny();
    for_each_string(&GENERAL, 4, &mut |bytes| check_stops(bytes, &lim));
}

#[test]
fn stop_exactness_on_realistic_input() {
    let lim = ValidatedLimits::DEFAULT;
    let input =
        b"ab\xC2\x85cd\x1b[1;2H\x1b]0;title\x07\x1b_Ga=T;xyz\x1b\\\xE2\x82\x1b[m\x1bP$qm\x1b\\tail";
    let (raw, whole) = run_chunks::<32>(&[input], &lim);
    let whole_events = normalise(raw.clone());
    for k in 0..raw.len() {
        let mut parser = ParserN::<32>::new();
        let mut first = Rec::stopping_at(k);
        let n = parser.feed(input, &lim, &mut first);
        let mut second = Rec::default();
        parser.feed(&input[n..], &lim, &mut second);
        first.events.extend(second.events);
        assert_eq!(normalise(first.events), whole_events, "stop {k}");
        assert_eq!(parser, whole);
    }
}

/// An intermediate between the last `;` and the final `u` leaves the parameter empty, so the Kitty keyboard forms
/// still drop it, whole or byte by byte (libghostty's accumulator is untouched by intermediates).
#[test]
fn an_intermediate_after_an_empty_tail_still_drops_it_whole_or_cut() {
    for bytes in [&b"\x1b[<; u"[..], b"\x1b[=5; u", b"\x1b[>;  u"] {
        check_whole::<32>(bytes, &[vec![3], vec![4, 5]], &ValidatedLimits::DEFAULT);
    }
}

// proptest's `prop_oneof!` expands to `std::sync::Arc`, which the engine lint list bans.
#[allow(clippy::disallowed_types)]
fn byte_strategy() -> impl Strategy<Value = u8> {
    prop_oneof![
        8 => 0x20u8..0x7f, 2 => Just(0x1b), 2 => Just(b'['), 1 => Just(b']'), 1 => Just(b'P'), 1 => Just(b'_'),
        3 => b'0'..=b'9', 2 => Just(b';'), 1 => Just(b':'), 2 => 0x20u8..0x30, 2 => 0x80u8..=0xff,
        1 => prop_oneof![Just(0x18u8), Just(0x1a), Just(0x07), Just(0x9c)], 1 => 0u8..0x20,
    ]
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(2000))]

    #[test]
    fn chunking_never_changes_events(
        bytes in prop::collection::vec(byte_strategy(), 0..2048),
        cuts in prop::collection::vec(0usize..2048, 0..8),
    ) {
        let mut cuts = cuts;
        cuts.sort_unstable();
        check_whole::<32>(&bytes, &[cuts], &ValidatedLimits::DEFAULT);
    }

    #[test]
    fn chunking_never_changes_events_with_tiny_limits(
        bytes in prop::collection::vec(byte_strategy(), 0..512),
        cuts in prop::collection::vec(0usize..512, 0..8),
    ) {
        let mut cuts = cuts;
        cuts.sort_unstable();
        check_whole::<3>(&bytes, &[cuts], &ValidatedLimits::tiny());
    }

    #[test]
    fn fast_path_equals_reference_random(bytes in prop::collection::vec(byte_strategy(), 0..4096)) {
        check_whole::<32>(&bytes, &[], &ValidatedLimits::DEFAULT);
    }

    #[test]
    fn chunk_invariant_stats_only(bytes in prop::collection::vec(byte_strategy(), 0..1024), cut in 0usize..1024) {
        let lim = ValidatedLimits::DEFAULT;
        let cut = cut.min(bytes.len());
        let (_, whole) = run_chunks::<32>(&[&bytes], &lim);
        let (_, split) = run_chunks::<32>(&[&bytes[..cut], &bytes[cut..]], &lim);
        prop_assert_eq!(whole.stats().chunk_invariant(), split.stats().chunk_invariant());
    }

    #[test]
    fn parser_stays_consistent(bytes in prop::collection::vec(byte_strategy(), 0..2048)) {
        let (_, parser) = run_chunks::<3>(&[&bytes], &ValidatedLimits::tiny());
        prop_assert!(parser.consistent());
    }
}

proptest! {
    #[test]
    fn random_bytes_chunk_independently_and_match_the_reference(
        bytes in prop::collection::vec(any::<u8>(), 0..4096),
        cuts in prop::collection::vec(any::<u8>(), 0..32),
    ) {
        let mut cuts: Vec<usize> = cuts.iter().map(|c| usize::from(*c) * 8).collect();
        cuts.sort_unstable();
        check_whole::<32>(&bytes, &[cuts], &ValidatedLimits::DEFAULT);
    }
}

#[test]
fn fast_path_equals_reference_corpus() {
    let corpus: [&[u8]; 14] = [
        b"\x1b[38;2;12;34;56;1;4mhello\x1b[0m",
        b"\x1b[38:2::12:34:56m\x1b[48;5;196m",
        b"\x1b[?1049h\x1b[2J\x1b[H",
        b"\x1b[200~pasted\x1b[201~",
        b"\x1b[5 q\x1b[>4;2m\x1b[>0q",
        b"\x1b]0;a title\x07\x1b]8;id=1;https://example.org\x1b\\link\x1b]8;;\x1b\\",
        b"\x1b_Gi=1,a=T,f=100;AAAA\x1b\\",
        b"\x1b[?2026h\x1b[?2026l",
        b"\x1b[<0;10;20M\x1b[<0;10;20m",
        b"\x1bP+q544e\x1b\\\x1bP$qm\x1b\\",
        "mixed é€😀 text\r\nsecond\x1b[Kline\r\n".as_bytes(),
        b"\x1b]52;c;SGVsbG8=\x07\x1b]7;file:///home\x07",
        b"\x1b[1;2;3;4;5;6;7;8;9;10;11;12;13;14;15;16;17;18;19;20;21;22;23;24;25;26;27;28;29;30;31;32H",
        b"\x1b(B\x1b)0\x0e\x0f\x1b7\x1b8\x1bc",
    ];
    let lim = ValidatedLimits::DEFAULT;
    for bytes in corpus {
        check_whole::<32>(bytes, &all_splits(bytes.len()), &lim);
    }
}
