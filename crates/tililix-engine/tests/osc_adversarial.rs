//! OSC adversarial inputs: budget boundaries, floods, chunking, totality.
#![allow(clippy::arithmetic_side_effects, clippy::indexing_slicing)]

mod decode_support;

use decode_support::{is, one, Shown};
use proptest::prelude::*;
use tililix_engine::parser::{
    Action, ColourOp, DecodeStats, Decoded, Decoder, Event, Flow, Link, Parser, ParserStats,
    SeqKind, Sink, Skip, StrKind, StringHandling, Support, ValidatedLimits, REGISTRY,
};

/// Runs `bytes` through a parser and hands every decode result to `f`.
fn each(bytes: &[u8], mut f: impl FnMut(Decoded<'_>)) {
    struct Each<'f> {
        decoder: Decoder,
        f: &'f mut dyn FnMut(Decoded<'_>),
    }
    impl Sink for Each<'_> {
        fn event(&mut self, event: Event<'_>) -> Flow {
            let result = self.decoder.decode_result(event);
            (self.f)(result);
            Flow::Continue
        }
    }
    let mut parser = Parser::new();
    let mut sink = Each {
        decoder: Decoder::new(),
        f: &mut f,
    };
    assert_eq!(
        parser.feed(bytes, &ValidatedLimits::DEFAULT, &mut sink),
        bytes.len()
    );
}

fn fed(bytes: &[u8]) -> (Parser, Shown) {
    let mut parser = Parser::new();
    let mut shown = Shown::default();
    parser.feed(bytes, &ValidatedLimits::DEFAULT, &mut shown);
    (parser, shown)
}

#[test]
fn title_budget_boundary_end_to_end() {
    for (len, accepted) in [(2048usize, true), (2049, false)] {
        let bytes = format!("\x1b]0;{}\x07", "a".repeat(len));
        let (parser, shown) = fed(bytes.as_bytes());
        assert_eq!(shown.results.len(), usize::from(accepted), "{len}");
        assert_eq!(
            parser.stats().strings_over_budget[StrKind::OscTitle.index()],
            u64::from(!accepted),
            "{len}"
        );
    }
    let wide = format!("\x1b]0;{}\x07", "\u{e9}".repeat(1024)); // 2048 bytes
    let mut seen = 0;
    each(wide.as_bytes(), |r| {
        let Ok(Action::Title(t)) = r else {
            panic!("{r:?}")
        };
        assert_eq!((t.len(), t.chars().count()), (1024, 512));
        seen += 1;
    });
    assert_eq!(seen, 1);
}

#[test]
fn hyperlink_bounds_end_to_end() {
    let uri = |n: usize| format!("\x1b]8;;{}\x07", "u".repeat(n));
    let long = "u".repeat(8192);
    assert_eq!(
        one(uri(8192).as_bytes()),
        is(Ok(Action::Hyperlink(Some(Link {
            id: None,
            uri: &long
        }))))
    );
    assert_eq!(one(uri(8193).as_bytes()), is(Err(Skip::Malformed)));
    // Payload `;` + uri: 8704 bytes pass the framer (and fail the URI cap), 8705 never reach the decoder.
    assert_eq!(one(uri(8703).as_bytes()), is(Err(Skip::Malformed)));
    let (parser, shown) = fed(uri(8704).as_bytes());
    assert!(shown.results.is_empty());
    assert_eq!(
        parser.stats().strings_over_budget[StrKind::OscHyperlink.index()],
        1
    );
    let id = |n: usize| format!("\x1b]8;id={};u\x07", "x".repeat(n));
    assert!(one(id(509).as_bytes()).starts_with("Ok(Hyperlink(Some("));
    assert_eq!(one(id(510).as_bytes()), is(Err(Skip::Malformed)));
}

#[test]
fn progress_bound_is_decode_time_not_framing() {
    use tililix_engine::parser::ProgressState;
    let at = format!("\x1b]9;4;1;{}7\x07", "0".repeat(59)); // payload 64 bytes
    let over = format!("\x1b]9;4;1;{}7\x07", "0".repeat(60)); // 65 bytes
    assert_eq!(
        one(at.as_bytes()),
        is(Ok(Action::Progress(ProgressState::Set(7))))
    );
    assert_eq!(one(over.as_bytes()), is(Err(Skip::Malformed)));
    let (parser, shown) = fed(over.as_bytes());
    assert_eq!(shown.results.len(), 1, "the framer delivered it");
    assert_eq!(
        parser.stats().strings_over_budget[StrKind::OscNotify.index()],
        0,
        "the parser did not refuse it: the decoder did"
    );
}

#[test]
fn palette_payload_at_budget_is_bounded_work() {
    let payload = "0;?;".repeat(1536); // 6144 bytes, the OSC 4 budget
    let bytes = format!("\x1b]4;{payload}\x07");
    let mut counted = None;
    each(bytes.as_bytes(), |r| {
        if let Ok(Action::Colour(ColourOp::Palette(items))) = r {
            counted = Some(items.iter().count());
        }
    });
    assert_eq!(counted, Some(1536));
    let over = format!("\x1b]4;{payload}0\x07"); // 6145 bytes
    let (parser, shown) = fed(over.as_bytes());
    assert!(shown.results.is_empty());
    assert_eq!(
        parser.stats().strings_over_budget[StrKind::OscPalette.index()],
        1
    );
}

#[test]
fn separator_flood_yields_nothing() {
    let flood = format!("\x1b]4;{}\x07", ";".repeat(6144));
    assert_eq!(one(flood.as_bytes()), is(Err(Skip::Malformed)));
    let flood = format!("\x1b]10;{}\x07", ";".repeat(2048));
    assert_eq!(one(flood.as_bytes()), is(Err(Skip::Malformed)));
}

#[test]
fn lossy_expansion_is_at_most_three_times() {
    let mut bytes = b"\x1b]9;".to_vec();
    bytes.extend(std::iter::repeat_n(0xFFu8, 4096));
    bytes.push(0x07);
    let mut seen = 0;
    each(&bytes, |r| {
        let Ok(Action::Notify(n)) = r else {
            panic!("{r:?}")
        };
        assert_eq!(n.body.len(), 3 * 4096);
        seen += 1;
    });
    assert_eq!(seen, 1);
}

#[test]
fn pwd_bytes_are_never_interpreted() {
    for payload in [
        &b"file://evil/../../etc"[..],
        b"\xff\xfe",
        b"/a\x7fb",
        b"%00%2e%2e",
    ] {
        let mut bytes = b"\x1b]7;".to_vec();
        bytes.extend_from_slice(payload);
        bytes.push(0x07);
        let mut seen = 0;
        each(&bytes, |r| {
            assert_eq!(r, Ok(Action::Pwd(payload)));
            seen += 1;
        });
        assert_eq!(seen, 1);
    }
}

#[test]
fn titles_keep_controls_and_bidi_for_the_host() {
    let bytes = "\x1b]0;a\u{7f}b\u{202e}c\x07";
    let mut seen = 0;
    each(bytes.as_bytes(), |r| {
        assert_eq!(r, Ok(Action::Title("a\u{7f}b\u{202e}c")));
        seen += 1;
    });
    assert_eq!(seen, 1);
}

#[test]
fn dangerous_conemu_forms_are_never_acted_on() {
    let forms = [
        "\x1b]9;7;touch /tmp/x\x07",
        "\x1b]9;6;macro\x07",
        "\x1b]9;8;HOME\x07",
        "\x1b]9;2;box\x07",
        "\x1b]9;3;tab\x07",
        "\x1b]9;11;c\x07",
        "\x1b]9;1;500\x07",
        "\x1b]9;5\x07",
        "\x1b]9;10;1\x07",
    ];
    for form in forms {
        let mut seen = 0;
        each(form.as_bytes(), |r| {
            assert_eq!(r, Err(Skip::Ignored), "{form:?}");
            seen += 1;
        });
        assert_eq!(seen, 1, "{form:?}");
    }
}

#[test]
fn a_flood_of_titles_is_decoded_without_growth() {
    let stream = b"\x1b]0;x\x07\x1b]2;y\x1b\\".repeat(50_000);
    let (mut titles, mut other) = (0u64, 0u64);
    each(&stream, |r| match r {
        Ok(Action::Title(_)) => titles += 1,
        _ => other += 1,
    });
    assert_eq!((titles, other), (100_000, 0));
}

/// Small-string sequences used by the chunking tests (both terminators, every decoder family).
const SEQS: &[&[u8]] = &[
    b"\x1b]0;title\x07",
    b"\x1b]2;t\xc3\xa9\x1b\\",
    b"\x1b]7;file:///a/b\x07",
    b"\x1b]8;id=1;https://a.test/x\x07",
    b"\x1b]8;;\x1b\\",
    b"\x1b]9;hello\x07",
    b"\x1b]9;4;1;42\x07",
    b"\x1b]9;9;/p\x07",
    b"\x1b]9;12\x07",
    b"\x1b]9;7;run\x07",
    b"\x1b]777;notify;T;B\x07",
    b"\x1b]133;A;aid=1;k=s\x07",
    b"\x1b]133;D;0\x07",
    b"\x1b]4;1;rgb:ff/00/00;2;?\x07",
    b"\x1b]10;red;?\x1b\\",
    b"\x1b]104;1;2\x07",
    b"\x1b]104\x07",
    b"\x1b]110\x07",
    b"\x1b]0;a\x01b\x07",
    b"\x1b]133;N;aid=2\x07",
    b"\x1b]133;P;k=c\x1b\\",
];

fn results_of(pieces: &[&[u8]]) -> (Vec<String>, DecodeStats, ParserStats) {
    let mut parser = Parser::new();
    let mut shown = Shown::default();
    for piece in pieces {
        assert_eq!(
            parser.feed(piece, &ValidatedLimits::DEFAULT, &mut shown),
            piece.len()
        );
    }
    (
        shown.results,
        *shown.decoder.stats(),
        parser.stats().chunk_invariant(),
    )
}

#[test]
fn every_split_gives_the_whole_feeds_results() {
    // Axes: the cut offset (every byte of every sequence). Fixed, and why: the default limits (budget edges have
    // their own end-to-end tests above, and a 2-byte budget would refuse most of these sequences); one cut (several
    // cuts are the proptest below); small strings only (a stream's `Data` events are chunk dependent by design,
    // see the next test). Compared: every decode result, the decoder counters and the chunk-invariant parser counters.
    // Regression net, not a mutation target: the decoders are stateless functions, so no edit of them can make a
    // result depend on the chunking (the mutation for this contract lives in parser-core's split tests).
    for seq in SEQS {
        let whole = results_of(&[seq]);
        for cut in 0..=seq.len() {
            assert_eq!(
                results_of(&[&seq[..cut], &seq[cut..]]),
                whole,
                "{:?} cut at {cut}",
                String::from_utf8_lossy(seq)
            );
        }
    }
}

#[test]
fn a_stream_osc_splits_up_to_its_data_events() {
    // `Data` slicing follows the feed boundaries: compare `Begin`, `End` and the counters only.
    let seq: &[u8] = b"\x1b]52;c;AAAA\x07";
    let whole = results_of(&[seq]);
    for cut in 0..=seq.len() {
        let split = results_of(&[&seq[..cut], &seq[cut..]]);
        assert_eq!(split.0.first(), whole.0.first(), "cut at {cut}");
        assert_eq!(split.0.last(), whole.0.last(), "cut at {cut}");
        assert_eq!((split.1, split.2), (whole.1, whole.2), "cut at {cut}");
    }
}

proptest! {
    /// Axes: the cut points (0 to 3, anywhere) and the mix of known sequences with C0-control noise. Fixed: the default
    /// limits, and no ESC or printable byte in the noise: only `SEQS` can open a string, none of them is a stream
    /// (whose `Data` events are chunk dependent by design), and `Print` runs, which split at feed boundaries by
    /// design, never occur.
    // proptest's `prop_oneof!` expands to `std::sync::Arc`, which the crate's clippy config bans.
    #[allow(clippy::disallowed_types)]
    #[test]
    fn random_osc_streams_are_chunk_independent(
        parts in proptest::collection::vec(
            prop_oneof![
                proptest::sample::select(SEQS.to_vec()).prop_map(<[u8]>::to_vec),
                proptest::collection::vec(any::<u8>().prop_filter("C0 controls but ESC", |b| *b < 0x20 && *b != 0x1b), 0..30),
            ],
            1..8,
        ),
        cuts in proptest::collection::vec(any::<u16>(), 0..4),
    ) {
        let bytes: Vec<u8> = parts.concat();
        let mut points: Vec<usize> = cuts.iter().map(|c| usize::from(*c) % (bytes.len() + 1)).collect();
        points.sort_unstable();
        let mut pieces: Vec<&[u8]> = Vec::new();
        let mut from = 0;
        for p in points {
            pieces.push(&bytes[from..p]);
            from = p;
        }
        pieces.push(&bytes[from..]);
        prop_assert_eq!(results_of(&pieces), results_of(&[&bytes]));
    }
}

#[test]
fn every_osc_row_survives_hostile_payloads() {
    let mut payloads: Vec<Vec<u8>> = vec![
        vec![],
        b";".to_vec(),
        vec![b';'; 300],
        vec![0xff; 64],
        b"rgb:".to_vec(),
        b"?;?;?".to_vec(),
        b"id=;".to_vec(),
        "\u{e9}".repeat(100).into_bytes(),
        (0u8..=255)
            .filter(|b| !matches!(b, 0x07 | 0x18 | 0x1a | 0x1b))
            .collect(),
    ];
    payloads.push(b"4;".repeat(200));
    for def in REGISTRY.iter().filter(|d| d.kind == SeqKind::Osc) {
        if !matches!(def.handling, Some(StringHandling::Small(_))) {
            continue;
        }
        for payload in &payloads {
            let mut bytes = format!("\x1b]{};", def.final_or_number).into_bytes();
            bytes.extend_from_slice(payload);
            bytes.push(0x07);
            let mut results = 0;
            each(&bytes, |r| {
                results += 1;
                assert!(
                    r.is_err() || def.support == Support::Supported,
                    "{}: {r:?}",
                    def.id
                );
            });
            assert!(results <= 1, "{}: {results} events", def.id);
        }
    }
}
