//! OSC, DCS, APC, PM and SOS: kinds, terminators, budgets, latching, streams, sink aborts.

use super::{csi_ev, events32, run_chunks, stats32, text, Rec};
use crate::parser::reference::{normalise, Ev};
use crate::parser::{
    AbortReason, Event, Flow, Limits, Parser, ParserN, Sink, StrKind, StreamEvent, StreamKind,
    Terminator, ValidatedLimits,
};

fn osc(number: u16, payload: &[u8], term: Terminator) -> Ev {
    Ev::Osc {
        number,
        payload: payload.to_vec(),
        term,
    }
}

fn no_string_events(events: &[Ev]) -> bool {
    !events
        .iter()
        .any(|e| matches!(e, Ev::Osc { .. } | Ev::Dcs { .. } | Ev::End(_)))
}

#[test]
fn osc_number_forms() {
    assert_eq!(events32(b"\x1b]0;x\x07"), [osc(0, b"x", Terminator::Bel)]);
    assert_eq!(events32(b"\x1b]1;x\x07"), [osc(1, b"x", Terminator::Bel)]);
    assert_eq!(
        events32(b"\x1b]133;A\x07"),
        [osc(133, b"A", Terminator::Bel)]
    );
    for skipped in [
        &b"\x1b]00;x\x07"[..],
        b"\x1b]+0;x\x07",
        b"\x1b]12345;x\x07",
        b"\x1b];x\x07",
        b"\x1b]x;y\x07",
        b"\x1b]9999;x\x07",
        b"\x1b]0x;y\x07",
    ] {
        assert!(events32(skipped).is_empty(), "{skipped:?}");
    }
}

#[test]
fn a_c0_byte_inside_the_number_skips_the_osc() {
    assert!(events32(b"\x1b]5\x012;c;QQ\x07").is_empty());
    assert!(events32(b"\x1b]5\x012;c;QQ\x1b\\").is_empty());
}

#[test]
fn an_osc_without_a_semicolon_is_dispatched_with_an_empty_payload_when_known() {
    assert_eq!(events32(b"\x1b]104\x07"), [osc(104, b"", Terminator::Bel)]);
    assert_eq!(events32(b"\x1b]112\x1b\\"), [osc(112, b"", Terminator::St)]);
    assert_eq!(events32(b"\x1b]0\x07"), [osc(0, b"", Terminator::Bel)]);
    assert!(events32(b"\x1b]9999\x07").is_empty());
    assert!(events32(b"\x1b]52\x07").is_empty());
    assert!(events32(b"\x1b]1337\x1b\\").is_empty());
}

#[test]
fn an_osc_payload_drops_c0_and_keeps_del_and_high_bytes() {
    assert_eq!(
        events32(b"\x1b]0;a\x01b\x7f\xC3\xA9\x07"),
        [osc(0, b"ab\x7f\xC3\xA9", Terminator::Bel)]
    );
}

#[test]
fn bel_terminates_osc_only() {
    let dcs = events32(b"\x1bP$qa\x07b\x1b\\");
    assert_eq!(
        dcs,
        [Ev::Dcs {
            params: vec![],
            inter: vec![b'$'],
            fin: b'q',
            payload: b"a\x07b".to_vec()
        }]
    );
    assert_eq!(
        events32(b"\x1b_Ga\x07b\x1b\\"),
        [
            Ev::Begin(StreamKind::ApcKitty),
            Ev::Data(b"a\x07b".to_vec()),
            Ev::End(Terminator::St)
        ]
    );
    assert_eq!(events32(b"\x1b]9999;abc\x07A"), [text("A")]);
    assert_eq!(events32(b"\x1bPqa\x07b\x1b\\X"), [text("X")]);
    assert_eq!(events32(b"\x1bXab\x07c\x1b\\X"), [text("X")]);
}

#[test]
fn a_dcs_payload_keeps_c0_and_drops_del() {
    assert_eq!(
        events32(b"\x1bP$q\x01\x7f\x02\x1b\\"),
        [Ev::Dcs {
            params: vec![],
            inter: vec![b'$'],
            fin: b'q',
            payload: vec![1, 2]
        }]
    );
}

#[test]
fn strings_end_only_with_st_or_bel_examples() {
    assert_eq!(events32(b"\x1b]0;t\x1b[A"), [csi_ev(&[], b'A')]);
    assert_eq!(events32(b"\x1bP$qm\x1b[A"), [csi_ev(&[], b'A')]);
    assert_eq!(events32(b"\x1bXabc\x1b[A"), [csi_ev(&[], b'A')]);
    assert_eq!(events32(b"\x1b^abc\x1b[A"), [csi_ev(&[], b'A')]);
    assert_eq!(events32(b"\x1b]9999;abc\x1b[A"), [csi_ev(&[], b'A')]);
    assert_eq!(events32(b"\x1b]0;t\x1b\x1b\\"), [Ev::Esc(vec![], b'\\')]);
    assert_eq!(events32(b"\x1b]0;t\x1b7"), [Ev::Esc(vec![], b'7')]);
    let s = stats32(b"\x1b]0;t\x1b[A");
    assert_eq!((s.strings_cancelled_by_esc, s.strings_cancelled), (1, 0));
    let s = stats32(b"\x1b]0;t\x1b\x18");
    assert_eq!((s.strings_cancelled_by_esc, s.strings_cancelled), (1, 0));
}

#[test]
fn esc_then_a_high_byte_in_a_string_counts_both() {
    let input = "\x1b]0;t\x1bé".as_bytes();
    assert_eq!(events32(input), [text("é")]);
    let s = stats32(input);
    assert_eq!(
        (s.strings_cancelled_by_esc, s.cancelled_by_high_byte),
        (1, 1)
    );
}

#[test]
fn cut_clipboard_write_never_runs() {
    for (name, head, begin) in [
        ("osc52", &b"\x1b]52;c;QQ"[..], StreamKind::Osc52),
        ("apc g", b"\x1b_Ga=T,x", StreamKind::ApcKitty),
    ] {
        for (cut, next) in [
            (&b"\x1b["[..], csi_ev(&[], b'A')),
            (b"\x1b]", Ev::Esc(vec![], b'x')),
            (b"\x1bx", Ev::Esc(vec![], b'x')),
        ] {
            let mut input = head.to_vec();
            input.extend_from_slice(cut);
            input.extend_from_slice(if cut == b"\x1b[" {
                b"A"
            } else if cut == b"\x1b]" {
                b"0;t\x07"
            } else {
                b""
            });
            let events = events32(&input);
            assert!(
                !events.iter().any(|e| matches!(e, Ev::End(_))),
                "{name} {cut:?}"
            );
            assert_eq!(events.first(), Some(&Ev::Begin(begin)), "{name}");
            assert!(
                events.contains(&Ev::Abort(AbortReason::Cancelled)),
                "{name} {cut:?}"
            );
            if cut == b"\x1b[" {
                assert_eq!(events.last(), Some(&next));
            }
        }
    }
}

#[test]
fn a_cancelling_byte_at_every_payload_offset_dispatches_nothing() {
    let templates: [(&str, &[u8]); 7] = [
        ("osc small", b"\x1b]0;hello"),
        ("osc stream", b"\x1b]52;c;QQ=="),
        ("dcs small", b"\x1bP$qmmm"),
        ("apc stream", b"\x1b_Ga=T,x"),
        ("osc skip", b"\x1b]9999;abc"),
        ("sos", b"\x1bXabc"),
        ("pm", b"\x1b^abc"),
    ];
    for cancel in [0x18u8, 0x1A] {
        for (name, template) in templates {
            let first = if name == "dcs small" { 4 } else { 2 };
            for cut in first..=template.len() {
                let mut input = template[..cut].to_vec();
                input.push(cancel);
                input.extend_from_slice(b"\x1b[A");
                let events = events32(&input);
                assert!(no_string_events(&events), "{name} cut {cut}");
                assert_eq!(events.last(), Some(&csi_ev(&[], b'A')), "{name} cut {cut}");
                let began = events.iter().any(|e| matches!(e, Ev::Begin(_)));
                assert_eq!(
                    began,
                    events.contains(&Ev::Abort(AbortReason::Cancelled)),
                    "{name} cut {cut}"
                );
                assert_eq!(stats32(&input).strings_cancelled, 1, "{name} cut {cut}");
            }
        }
    }
}

#[test]
fn apc_payload_bytes_never_start_sequences() {
    let prefixes: [&[u8]; 9] = [
        b"\x1b]",
        b"\x1b]0;",
        b"\x1b]52;",
        b"\x1b]9999;",
        b"\x1bP$q",
        b"\x1bPq",
        b"\x1b_",
        b"\x1b_G",
        b"\x1bX",
    ];
    for prefix in prefixes {
        for byte in 0x80..=0xFFu8 {
            for payload in [vec![byte], vec![0xC4, 0x9B, byte], vec![0xC2, 0x9B, byte]] {
                let mut input = prefix.to_vec();
                input.extend_from_slice(&payload);
                input.extend_from_slice(b"\x1b\\");
                let events = events32(&input);
                assert!(
                    !events.iter().any(|e| matches!(
                        e,
                        Ev::Csi { .. } | Ev::Control(_) | Ev::Text(_) | Ev::Esc(..)
                    )),
                    "{prefix:?} {payload:02x?}: {events:?}"
                );
                let s = stats32(&input);
                assert_eq!(
                    (
                        s.cancelled_by_high_byte,
                        s.strings_cancelled,
                        s.strings_cancelled_by_esc
                    ),
                    (0, 0, 0)
                );
                let (_, parser) = run_chunks::<32>(&[&input], &ValidatedLimits::DEFAULT);
                assert!(parser.is_ground());
            }
        }
    }
}

fn five_byte_limits() -> ValidatedLimits {
    let mut limits = Limits::DEFAULT;
    for kind in StrKind::ALL {
        limits = limits.with_budget(kind, 5);
    }
    limits.validated().unwrap()
}

#[test]
fn string_budget_boundary_per_kind() {
    let table: [(StrKind, &[u8]); 13] = [
        (StrKind::OscTitle, b"\x1b]0;"),
        (StrKind::OscPwd, b"\x1b]7;"),
        (StrKind::OscPalette, b"\x1b]4;"),
        (StrKind::OscDynamicColour, b"\x1b]10;"),
        (StrKind::OscHyperlink, b"\x1b]8;"),
        (StrKind::OscNotify, b"\x1b]9;"),
        (StrKind::OscPrompt, b"\x1b]133;"),
        (StrKind::DcsDecrqss, b"\x1bP$q"),
        (StrKind::DcsXtgettcap, b"\x1bP+q"),
        (StrKind::Osc52, b"\x1b]52;"),
        (StrKind::Osc5522, b"\x1b]5522;"),
        (StrKind::Osc1337, b"\x1b]1337;"),
        (StrKind::ApcKitty, b"\x1b_G"),
    ];
    let covered: Vec<StrKind> = table.iter().map(|(k, _)| *k).collect();
    for kind in StrKind::ALL {
        assert!(
            covered.contains(&kind) || kind == StrKind::OscProgress,
            "{kind:?} has no row"
        );
    }
    let lim = five_byte_limits();
    for (kind, prefix) in table {
        let run = |len: usize| {
            let mut input = prefix.to_vec();
            input.extend(std::iter::repeat_n(b'x', len));
            input.extend_from_slice(b"\x1b\\\x1b[A");
            run_chunks::<32>(&[&input], &lim)
        };
        let (events, parser) = run(5);
        assert_eq!(events.last(), Some(&csi_ev(&[], b'A')), "{kind:?}");
        assert_eq!(
            parser.stats().strings_over_budget[kind.index()],
            0,
            "{kind:?}"
        );
        if kind.is_stream() {
            let data: Vec<u8> = events
                .iter()
                .filter_map(|e| {
                    if let Ev::Data(d) = e {
                        Some(d.clone())
                    } else {
                        None
                    }
                })
                .flatten()
                .collect();
            assert_eq!(data, b"xxxxx", "{kind:?}");
            assert!(
                events.iter().any(|e| matches!(e, Ev::End(Terminator::St))),
                "{kind:?}"
            );
        } else {
            assert_eq!(events.len(), 2, "{kind:?}: the string and the CSI");
        }
        let (events, parser) = run(6);
        assert_eq!(events.last(), Some(&csi_ev(&[], b'A')), "{kind:?}");
        assert_eq!(
            parser.stats().strings_over_budget[kind.index()],
            1,
            "{kind:?}"
        );
        assert!(
            no_string_events(&events),
            "{kind:?} over budget must dispatch nothing"
        );
        if kind.is_stream() {
            let aborts = events
                .iter()
                .filter(|e| matches!(e, Ev::Abort(AbortReason::OverBudget)))
                .count();
            assert_eq!(aborts, 1, "{kind:?}");
            let data: usize = events
                .iter()
                .map(|e| if let Ev::Data(d) = e { d.len() } else { 0 })
                .sum();
            assert_eq!(data, 5, "{kind:?}");
        } else {
            assert_eq!(events.len(), 1, "{kind:?}");
        }
        assert!(parser.consistent());
    }
}

#[test]
fn unsupported_string_kinds_buffer_nothing() {
    for prefix in [
        &b"\x1b]9999;"[..],
        b"\x1bPq",
        b"\x1b_x",
        b"\x1b^",
        b"\x1bX",
        b"\x1bP1000p",
    ] {
        let mut parser = Parser::new();
        let mut rec = Rec::default();
        let lim = ValidatedLimits::DEFAULT;
        parser.feed(prefix, &lim, &mut rec);
        let chunk = vec![b'z'; 4096];
        for _ in 0..256 {
            parser.feed(&chunk, &lim, &mut rec);
        }
        parser.feed(b"\x1b\\", &lim, &mut rec);
        assert!(rec.events.is_empty(), "{prefix:?}");
        assert_eq!(parser.stats().buffer_peak, 0, "{prefix:?}");
        assert!(parser.is_ground());
    }
}

#[test]
fn a_thousand_over_budget_strings_do_not_grow_memory() {
    let mut parser = Parser::new();
    let mut rec = Rec::default();
    let capacity = parser.buf.capacity();
    let mut one = b"\x1b]0;".to_vec();
    one.extend_from_slice(&[b'x'; 3000]);
    one.push(0x07);
    for _ in 0..1000 {
        parser.feed(&one, &ValidatedLimits::DEFAULT, &mut rec);
    }
    assert!(rec.events.is_empty());
    assert_eq!(
        parser.stats().strings_over_budget[StrKind::OscTitle.index()],
        1000
    );
    assert_eq!(parser.buf.capacity(), capacity);
    assert!(parser.stats().buffer_peak <= 2048);
}

#[test]
fn limits_are_latched_per_string() {
    let mut wide = Limits::DEFAULT
        .with_budget(StrKind::OscTitle, 6)
        .validated()
        .unwrap();
    let narrow = Limits::DEFAULT
        .with_budget(StrKind::OscTitle, 2)
        .validated()
        .unwrap();
    let mut parser = Parser::new();
    let mut rec = Rec::default();
    parser.feed(b"\x1b]0;ab", &wide, &mut rec);
    wide = narrow;
    parser.feed(b"cd\x07", &wide, &mut rec);
    assert_eq!(rec.events, [osc(0, b"abcd", Terminator::Bel)]);
    parser.feed(b"\x1b]0;abc\x07", &wide, &mut rec);
    assert_eq!(
        rec.events.len(),
        1,
        "the next string uses the lowered budget"
    );
    assert_eq!(
        parser.stats().strings_over_budget[StrKind::OscTitle.index()],
        1
    );
}

#[test]
fn a_stream_over_budget_emits_one_abort_and_skips_the_rest() {
    let lim = ValidatedLimits::tiny();
    let mut input = b"\x1b_G".to_vec();
    input.extend_from_slice(&[b'a'; 1000]);
    input.extend_from_slice(b"\x1b\\\x1b[A");
    let (events, parser) = run_chunks::<32>(&[&input], &lim);
    assert_eq!(
        normalise(events),
        [
            Ev::Begin(StreamKind::ApcKitty),
            Ev::Data(b"aa".to_vec()),
            Ev::Abort(AbortReason::OverBudget),
            csi_ev(&[], b'A')
        ]
    );
    assert_eq!(
        parser.stats().strings_over_budget[StrKind::ApcKitty.index()],
        1
    );
}

#[test]
fn apc_first_survives_a_feed_boundary_and_a_non_g_apc_is_skipped() {
    let (events, _) = run_chunks::<32>(&[b"\x1b_", b"Gx\x1b\\"], &ValidatedLimits::DEFAULT);
    assert_eq!(
        normalise(events),
        [
            Ev::Begin(StreamKind::ApcKitty),
            Ev::Data(b"x".to_vec()),
            Ev::End(Terminator::St)
        ]
    );
    assert!(events32(b"\x1b_xabc\x1b\\").is_empty());
    assert!(events32(b"\x1b_\x1b\\").is_empty());
}

#[test]
fn a_stream_kind_with_no_data_after_the_semicolon_still_frames() {
    assert_eq!(
        events32(b"\x1b]52;\x1b\\"),
        [Ev::Begin(StreamKind::Osc52), Ev::End(Terminator::St)]
    );
    assert_eq!(
        events32(b"\x1b_G\x1b\\"),
        [Ev::Begin(StreamKind::ApcKitty), Ev::End(Terminator::St)]
    );
}

#[test]
fn stream_sink_abort() {
    let mut parser = Parser::new();
    let mut rec = Rec::aborting_at(2);
    let lim = ValidatedLimits::DEFAULT;
    parser.feed(b"\x1b_Gone", &lim, &mut rec);
    parser.feed(b"two", &lim, &mut rec);
    parser.feed(b"three\x1b\\\x1b[A", &lim, &mut rec);
    assert_eq!(
        rec.events,
        [
            Ev::Begin(StreamKind::ApcKitty),
            Ev::Data(b"one".to_vec()),
            Ev::Data(b"two".to_vec()),
            csi_ev(&[], b'A')
        ]
    );
    assert_eq!(parser.stats().streams_aborted_by_sink, 1);
    assert_eq!(parser.stats().strings_over_budget, [0; 14]);
}

#[test]
fn stream_sink_abort_at_begin_and_end() {
    let lim = ValidatedLimits::DEFAULT;
    let mut at_begin = Parser::new();
    let mut rec = Rec::aborting_at(0);
    at_begin.feed(b"\x1b_Gabc", &lim, &mut rec);
    assert_eq!(rec.events, [Ev::Begin(StreamKind::ApcKitty)]);
    let mut over = ParserN::<32>::new();
    over.feed(b"\x1b_Gabc", &ValidatedLimits::tiny(), &mut Rec::default());
    assert_eq!(
        at_begin, over,
        "the abort state is the over-budget skip state"
    );
    at_begin.feed(b"\x1b\\\x1b[A", &lim, &mut rec);
    assert_eq!(rec.events.last(), Some(&csi_ev(&[], b'A')));

    struct AbortEverywhereButBegin;
    impl Sink for AbortEverywhereButBegin {
        fn event(&mut self, event: Event<'_>) -> Flow {
            match event {
                Event::Stream(StreamEvent::Begin(_) | StreamEvent::Data(_)) => Flow::Continue,
                _ => Flow::AbortStream,
            }
        }
    }
    let mut parser = Parser::new();
    parser.feed(
        b"\x1b_Gabc\x1b\\\x1b[A\x1b]0;x\x07hello",
        &lim,
        &mut AbortEverywhereButBegin,
    );
    assert_eq!(
        parser.stats().streams_aborted_by_sink,
        0,
        "AbortStream from End or other events is Continue"
    );
    assert!(parser.is_ground());
}
