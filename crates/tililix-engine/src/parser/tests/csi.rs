//! ESC, CSI and the DCS header: shapes, limits, refusals, interrupts and the fast path.

use super::{csi_ev, events32, run_chunks, stats32, text, Rec};
use crate::parser::reference::Ev;
use crate::parser::{Leader, Parser, ParserStats, StreamKind, Terminator, ValidatedLimits};

fn refusals(s: &ParserStats) -> u64 {
    s.csi_params_dropped + s.csi_intermediates_dropped + s.csi_malformed + s.csi_colon_dropped
}

fn many_params(n: usize, fin: u8) -> Vec<u8> {
    let mut v = b"\x1b[".to_vec();
    v.extend(std::iter::repeat_n(b"1;", n.saturating_sub(1)).flatten());
    v.push(b'1');
    v.push(fin);
    v
}

#[test]
fn csi_parameter_shapes() {
    assert_eq!(events32(b"\x1b[m"), [csi_ev(&[], b'm')]);
    assert_eq!(events32(b"\x1b[;m"), [csi_ev(&[0, 0], b'm')]);
    assert_eq!(events32(b"\x1b[0m"), [csi_ev(&[0], b'm')]);
    assert_eq!(events32(b"\x1b[;;;m"), [csi_ev(&[0, 0, 0, 0], b'm')]);
    assert_eq!(events32(b"\x1b[10;20H"), [csi_ev(&[10, 20], b'H')]);
    assert_eq!(
        events32(b"\x1b[?25h"),
        [Ev::Csi {
            leader: Some(Leader::Question),
            params: vec![25],
            colons: 0,
            inter: vec![],
            fin: b'h'
        }]
    );
    assert_eq!(
        events32(b"\x1b[ q"),
        [Ev::Csi {
            leader: None,
            params: vec![],
            colons: 0,
            inter: vec![b' '],
            fin: b'q'
        }]
    );
}

#[test]
fn a_trailing_empty_parameter_is_dropped_only_for_the_kitty_keyboard_forms() {
    let eq = |params: &[u16], fin: u8| Ev::Csi {
        leader: Some(Leader::Eq),
        params: params.to_vec(),
        colons: 0,
        inter: vec![],
        fin,
    };
    let cases: [(&[u8], &[u16]); 5] = [
        (b"\x1b[=5;u", &[5]),
        (b"\x1b[=;u", &[0]),
        (b"\x1b[=5;0u", &[5, 0]),
        (b"\x1b[=5;;u", &[5, 0]),
        (b"\x1b[=u", &[]),
    ];
    for (bytes, params) in cases {
        let whole = events32(bytes);
        assert_eq!(whole, [eq(params, b'u')], "{bytes:?}");
        let chunks: Vec<&[u8]> = bytes.chunks(1).collect();
        let (events, _) = run_chunks::<32>(&chunks, &ValidatedLimits::DEFAULT);
        assert_eq!(crate::parser::reference::normalise(events), whole);
    }
    for (bytes, leader, params) in [
        (&b"\x1b[>8;u"[..], Leader::Gt, &[8u16][..]),
        (b"\x1b[<2;u", Leader::Lt, &[2]),
        (b"\x1b[>8;1u", Leader::Gt, &[8, 1]),
    ] {
        let want = Ev::Csi {
            leader: Some(leader),
            params: params.to_vec(),
            colons: 0,
            inter: vec![],
            fin: b'u',
        };
        assert_eq!(events32(bytes), [want], "{bytes:?}");
    }
    assert_eq!(
        events32(b"\x1b[>8;m"),
        [Ev::Csi {
            leader: Some(Leader::Gt),
            params: vec![8, 0],
            colons: 0,
            inter: vec![],
            fin: b'm'
        }]
    );
    assert_eq!(events32(b"\x1b[5;u"), [csi_ev(&[5, 0], b'u')]);
    assert_eq!(events32(b"\x1b[=5;c"), [eq(&[5, 0], b'c')]);
}

#[test]
fn thirty_one_and_thirty_two_parameters_dispatch() {
    for n in [31, 32] {
        let events = events32(&many_params(n, b'H'));
        assert_eq!(events, [csi_ev(&vec![1; n], b'H')], "{n} parameters");
    }
}

#[test]
fn parameter_saturation_and_count_boundaries() {
    assert_eq!(events32(b"\x1b[99999999999999H"), [csi_ev(&[65535], b'H')]);
    let mut forty = b"\x1b[".to_vec();
    forty.extend_from_slice(&[b'9'; 40]);
    forty.push(b'A');
    assert_eq!(events32(&forty), [csi_ev(&[65535], b'A')]);
    assert_eq!(
        events32(b"\x1b[65535;65536H"),
        [csi_ev(&[65535, 65535], b'H')]
    );
}

#[test]
fn over_limit_sequences_are_refused_not_truncated() {
    let ok_after = |bad: &[u8]| {
        let mut input = bad.to_vec();
        input.extend_from_slice(b"\x1b[1;1H");
        input
    };
    let cases: Vec<(&str, Vec<u8>)> = vec![
        ("33 params", many_params(33, b'H')),
        ("1000 params", many_params(1000, b'H')),
        ("3 intermediates", b"\x1b[ !\"p".to_vec()),
        (
            "100 intermediates",
            [b"\x1b[".as_slice(), &[b' '; 100], b"p"].concat(),
        ),
        ("colon on H", b"\x1b[1:2H".to_vec()),
        ("colon with leader", b"\x1b[?1:2h".to_vec()),
        ("colon with intermediate", b"\x1b[1:2 q".to_vec()),
        ("leader after param", b"\x1b[1?h".to_vec()),
        ("param after intermediate", b"\x1b[ 1q".to_vec()),
        ("doubled leader", b"\x1b[??h".to_vec()),
    ];
    for (name, bad) in cases {
        let (events, parser) = run_chunks::<32>(&[&ok_after(&bad)], &ValidatedLimits::DEFAULT);
        assert_eq!(events, [csi_ev(&[1, 1], b'H')], "{name}");
        assert_eq!(refusals(parser.stats()), 1, "{name}");
        let (events, parser) = run_chunks::<32>(&[&bad], &ValidatedLimits::DEFAULT);
        assert!(events.is_empty() && parser.is_ground(), "{name}");
    }
    let mut three_inter_esc = b"\x1b   F".to_vec();
    three_inter_esc.extend_from_slice(b"\x1b7");
    assert_eq!(events32(&three_inter_esc), [Ev::Esc(vec![], b'7')]);
    assert_eq!(stats32(&three_inter_esc).esc_intermediates_dropped, 1);
}

#[test]
fn refusal_precedence_one_counter() {
    let mut params_then_colon = b"\x1b[1:2".to_vec();
    params_then_colon.extend(std::iter::repeat_n(b";1", 40).flatten());
    params_then_colon.push(b'H');
    let s = stats32(&params_then_colon);
    assert_eq!(
        (s.csi_params_dropped, s.csi_colon_dropped, refusals(&s)),
        (1, 0, 1)
    );
    let s = stats32(b"\x1b[ !\":m");
    assert_eq!((s.csi_intermediates_dropped, refusals(&s)), (1, 1));
    let s = stats32(b"\x1b[1?;;;;;;;;;;;;;;;;;;;;;;;;;;;;;;;;;;;;;;;;m");
    assert_eq!((s.csi_malformed, refusals(&s)), (1, 1));
    let s = stats32(b"\x1b[ 1:2m");
    assert_eq!((s.csi_malformed, refusals(&s)), (1, 1));
    let s = stats32(b"\x1b[?1:2 q");
    assert_eq!((s.csi_colon_dropped, refusals(&s)), (1, 1));
}

#[test]
fn csi_with_embedded_c0_then_refused() {
    let mut input = b"\x1b[1\n2".to_vec();
    input.extend(std::iter::repeat_n(b";1", 40).flatten());
    input.push(b'H');
    assert_eq!(events32(&input), [Ev::Control(10)]);
    assert_eq!(
        events32(b"\x1b[1\n2H"),
        [Ev::Control(10), csi_ev(&[12], b'H')]
    );
}

#[test]
fn colons_survive_a_leader_or_intermediate_on_m() {
    assert_eq!(
        events32(b"\x1b[>4:2m"),
        [Ev::Csi {
            leader: Some(Leader::Gt),
            params: vec![4, 2],
            colons: 0b1,
            inter: vec![],
            fin: b'm'
        }]
    );
    assert_eq!(
        events32(b"\x1b[?4:2m"),
        [Ev::Csi {
            leader: Some(Leader::Question),
            params: vec![4, 2],
            colons: 0b1,
            inter: vec![],
            fin: b'm'
        }]
    );
    assert_eq!(
        events32(b"\x1b[4:2 m"),
        [Ev::Csi {
            leader: None,
            params: vec![4, 2],
            colons: 0b1,
            inter: vec![b' '],
            fin: b'm'
        }]
    );
    for refused in [&b"\x1b[4:2h"[..], b"\x1b[>4:2h", b"\x1b[4:2 q"] {
        assert!(events32(refused).is_empty(), "{refused:?}");
        assert_eq!(stats32(refused).csi_colon_dropped, 1, "{refused:?}");
    }
}

#[test]
fn colon_rules() {
    assert_eq!(
        events32(b"\x1b[38:2::1:2:3m"),
        [Ev::Csi {
            leader: None,
            params: vec![38, 2, 0, 1, 2, 3],
            colons: 0b11111,
            inter: vec![],
            fin: b'm'
        }]
    );
    let mut all_colons = b"\x1b[".to_vec();
    for _ in 0..31 {
        all_colons.extend_from_slice(b"1:");
    }
    all_colons.extend_from_slice(b"1m");
    let events = events32(&all_colons);
    assert_eq!(events.len(), 1);
    assert!(
        matches!(&events[0], Ev::Csi { params, colons, .. } if params.len() == 32 && *colons == 0x7FFF_FFFF)
    );
}

#[test]
fn high_byte_cancels_escape_and_csi_and_dcs_header() {
    for prefix in [
        &b"\x1b"[..],
        b"\x1b ",
        b"\x1b[",
        b"\x1b[1;2",
        b"\x1b[ ",
        b"\x1b[1:",
        b"\x1bP",
        b"\x1bP1",
        b"\x1bP$",
    ] {
        let mut input = prefix.to_vec();
        input.extend_from_slice("é\x1b[A".as_bytes());
        assert_eq!(
            events32(&input),
            [text("é"), csi_ev(&[], b'A')],
            "{prefix:?}"
        );
        let s = stats32(&input);
        assert_eq!(
            (s.cancelled_by_high_byte, s.dcs_header_dropped, refusals(&s)),
            (1, 0, 0),
            "{prefix:?}"
        );
    }
}

#[test]
fn esc_terminates_and_restarts() {
    assert_eq!(events32(b"\x1b\x1b[A"), [csi_ev(&[], b'A')]);
    assert_eq!(events32(b"\x1b[\x1b[A"), [csi_ev(&[], b'A')]);
    assert_eq!(events32(b"\x1b[1;2\x1b[A"), [csi_ev(&[], b'A')]);
    assert_eq!(events32(b"\x1b\\"), [Ev::Esc(vec![], b'\\')]);
    assert_eq!(events32(b"\x1bP1\x1b\\"), [Ev::Esc(vec![], b'\\')]);
    assert_eq!(events32(b"\x1b  F"), [Ev::Esc(vec![b' ', b' '], b'F')]);
}

#[test]
fn can_and_sub_cancel_sequences_and_print_nothing() {
    for cancel in [0x18u8, 0x1A] {
        for prefix in [
            &b"\x1b"[..],
            b"\x1b[1",
            b"\x1b[ ",
            b"\x1bP1",
            b"\x1b ",
            b"\x1b[1;2;3;4",
        ] {
            let mut input = prefix.to_vec();
            input.push(cancel);
            input.push(b'm');
            assert_eq!(events32(&input), [text("m")], "{prefix:?} {cancel:#x}");
        }
    }
}

#[test]
fn c0_executes_in_place_and_del_is_ignored_in_sequences() {
    assert_eq!(
        events32(b"\x1b\n7"),
        [Ev::Control(10), Ev::Esc(vec![], b'7')]
    );
    assert_eq!(events32(b"\x1b[1\x7f2H"), [csi_ev(&[12], b'H')]);
    assert_eq!(events32(b"\x1b\x7f7"), [Ev::Esc(vec![], b'7')]);
    assert_eq!(
        events32(b"\x1b[1;2;3;4\nH"),
        [Ev::Control(10), csi_ev(&[1, 2, 3, 4], b'H')]
    );
}

#[test]
fn dcs_header_cases() {
    let dcs = |params: &[u16], inter: &[u8], fin, payload: &[u8]| Ev::Dcs {
        params: params.to_vec(),
        inter: inter.to_vec(),
        fin,
        payload: payload.to_vec(),
    };
    assert_eq!(events32(b"\x1bP$qm\x1b\\"), [dcs(&[], b"$", b'q', b"m")]);
    assert_eq!(
        events32(b"\x1bP1;2$qm\x1b\\"),
        [dcs(&[1, 2], b"$", b'q', b"m")]
    );
    assert_eq!(events32(b"\x1bP$\nqm\x1b\\"), [dcs(&[], b"$", b'q', b"m")]);
    assert_eq!(
        events32(b"\x1bP+q544e\x1b\\"),
        [dcs(&[], b"+", b'q', b"544e")]
    );
    for (bad, name) in [
        (&b"\x1bP1:2$qm\x1b\\"[..], "colon"),
        (b"\x1bP?1$qm\x1b\\", "leader"),
        (b"\x1bP$1qm\x1b\\", "param after intermediate"),
        (b"\x1bP$$$qm\x1b\\", "three intermediates"),
        (
            b"\x1bP1;1;1;1;1;1;1;1;1;1;1;1;1;1;1;1;1;1;1;1;1;1;1;1;1;1;1;1;1;1;1;1;1$qm\x1b\\",
            "33 params",
        ),
    ] {
        let s = stats32(bad);
        assert!(events32(bad).is_empty(), "{name}");
        assert_eq!(
            (s.dcs_header_dropped, refusals(&s), s.strings_cancelled),
            (1, 0, 0),
            "{name}"
        );
    }
    for skipped in [&b"\x1bPq#0;2;0;0;0\x1b\\"[..], b"\x1bP1000p\x1b\\"] {
        assert!(events32(skipped).is_empty());
        assert_eq!(stats32(skipped).dcs_header_dropped, 0);
    }
}

#[test]
fn the_fast_path_is_taken_for_plain_sequences_and_equals_the_slow_path() {
    let plain = b"\x1b[38;5;196;1;4m";
    let s = stats32(plain);
    assert_eq!((s.fast_csi, s.slow_csi), (1, 0));
    let mut slow = Parser::new();
    let mut rec = Rec::default();
    for byte in plain {
        slow.feed(
            std::slice::from_ref(byte),
            &ValidatedLimits::DEFAULT,
            &mut rec,
        );
    }
    assert_eq!((slow.stats().fast_csi, slow.stats().slow_csi), (0, 1));
    assert_eq!(rec.events, events32(plain));
    for fallback in [
        &b"\x1b[1\n2H"[..],
        b"\x1b[1\x7f2H",
        b"\x1b[1\x1b[A",
        b"\x1b[1\xC3\xA9",
    ] {
        let s = stats32(fallback);
        assert!(s.slow_csi >= 1, "{fallback:?}");
    }
    let s = stats32(b"\x1b[1:2H");
    assert_eq!((s.slow_csi, s.csi_colon_dropped), (1, 1));
    let s = stats32(&many_params(33, b'H'));
    assert_eq!((s.slow_csi, s.csi_params_dropped), (1, 1));
}

#[test]
fn a_csi_cut_after_every_byte_equals_the_whole() {
    let input = b"\x1b[?1;2:3 !m\x1b[38:2::1:2:3m\x1b[1;2H";
    let whole = events32(input);
    let chunks: Vec<&[u8]> = input.chunks(1).collect();
    let (events, _) = run_chunks::<32>(&chunks, &ValidatedLimits::DEFAULT);
    assert_eq!(crate::parser::reference::normalise(events), whole);
    let _ = (StreamKind::Osc52, Terminator::St);
}
