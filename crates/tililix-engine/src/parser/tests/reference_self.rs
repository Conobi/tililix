//! The reference parser against the spec's own examples, before anything is compared to it.

use crate::parser::reference::{normalise, Ev, Reference};
use crate::parser::{AbortReason, Leader, StrKind, StreamKind, Terminator, ValidatedLimits};

fn run32(bytes: &[u8]) -> (Vec<Ev>, Reference<32>) {
    run_with::<32>(bytes, &ValidatedLimits::DEFAULT)
}

fn run_with<const P: usize>(bytes: &[u8], lim: &ValidatedLimits) -> (Vec<Ev>, Reference<P>) {
    let mut reference = Reference::<P>::new();
    let mut out = Vec::new();
    reference.feed(bytes, lim.get(), &mut out);
    (normalise(out), reference)
}

fn csi(params: &[u16], fin: u8) -> Ev {
    Ev::Csi {
        leader: None,
        params: params.to_vec(),
        colons: 0,
        inter: vec![],
        fin,
    }
}

#[test]
fn csi_shapes() {
    assert_eq!(run32(b"\x1b[1;2H").0, [csi(&[1, 2], b'H')]);
    assert_eq!(run32(b"\x1b[m").0, [csi(&[], b'm')]);
    assert_eq!(run32(b"\x1b[;m").0, [csi(&[0, 0], b'm')]);
    assert_eq!(run32(b"\x1b[1\n2H").0, [Ev::Control(10), csi(&[12], b'H')]);
    let (events, _) = run32(b"\x1b[?25h");
    assert_eq!(
        events,
        [Ev::Csi {
            leader: Some(Leader::Question),
            params: vec![25],
            colons: 0,
            inter: vec![],
            fin: b'h'
        }]
    );
    let (events, _) = run32(b"\x1b[38:2::1:2:3m");
    assert_eq!(
        events,
        [Ev::Csi {
            leader: None,
            params: vec![38, 2, 0, 1, 2, 3],
            colons: 31,
            inter: vec![],
            fin: b'm'
        }]
    );
}

#[test]
fn csi_refusals_count_once() {
    let (events, r) = run32(b"\x1b[1:2H");
    assert!(events.is_empty());
    assert_eq!(r.stats.csi_colon_dropped, 1);
    let (events, r) = run_with::<3>(b"\x1b[1;2;3;4m", &ValidatedLimits::DEFAULT);
    assert!(events.is_empty());
    assert_eq!(r.stats.csi_params_dropped, 1);
    let (_, r) = run32(b"\x1b[ !\"p");
    assert_eq!(r.stats.csi_intermediates_dropped, 1);
    let (_, r) = run32(b"\x1b[1?h");
    assert_eq!(r.stats.csi_malformed, 1);
}

#[test]
fn esc_forms() {
    assert_eq!(run32(b"\x1b7").0, [Ev::Esc(vec![], b'7')]);
    assert_eq!(run32(b"\x1b(B").0, [Ev::Esc(vec![b'('], b'B')]);
    assert_eq!(run32(b"\x1b\\").0, [Ev::Esc(vec![], b'\\')]);
    let (events, r) = run32(b"\x1b   F");
    assert!(events.is_empty());
    assert_eq!(r.stats.esc_intermediates_dropped, 1);
}

#[test]
fn strings_and_their_terminators() {
    let osc = |payload: &[u8], term| Ev::Osc {
        number: 0,
        payload: payload.to_vec(),
        term,
    };
    assert_eq!(run32(b"\x1b]0;hi\x07").0, [osc(b"hi", Terminator::Bel)]);
    assert_eq!(run32(b"\x1b]0;hi\x1b\\").0, [osc(b"hi", Terminator::St)]);
    let (events, r) = run32(b"\x1b]0;t\x1b[A");
    assert_eq!(events, [csi(&[], b'A')]);
    assert_eq!(r.stats.strings_cancelled_by_esc, 1);
    assert_eq!(
        run32(b"\x1b]52;c;QQ==\x1b\\").0,
        [
            Ev::Begin(StreamKind::Osc52),
            Ev::Data(b"c;QQ==".to_vec()),
            Ev::End(Terminator::St)
        ]
    );
    assert_eq!(
        run32(b"\x1b]52;c;QQ\x1b[A").0,
        [
            Ev::Begin(StreamKind::Osc52),
            Ev::Data(b"c;QQ".to_vec()),
            Ev::Abort(AbortReason::Cancelled),
            csi(&[], b'A')
        ]
    );
    assert_eq!(
        run32(b"\x1b_Ga=T\x1b\\").0,
        [
            Ev::Begin(StreamKind::ApcKitty),
            Ev::Data(b"a=T".to_vec()),
            Ev::End(Terminator::St)
        ]
    );
    assert_eq!(
        run32(b"\x1bP$qm\x1b\\").0,
        [Ev::Dcs {
            params: vec![],
            inter: vec![b'$'],
            fin: b'q',
            payload: b"m".to_vec()
        }]
    );
    assert_eq!(
        run32(b"\x1b]104\x07").0,
        [Ev::Osc {
            number: 104,
            payload: vec![],
            term: Terminator::Bel
        }]
    );
    assert!(run32(b"\x1b]00;x\x07").0.is_empty());
    assert!(run32(b"\x1b]52\x07").0.is_empty());
}

#[test]
fn over_budget_strings_are_refused_whole() {
    let tiny = ValidatedLimits::tiny();
    let (events, r) = run_with::<32>(b"\x1b]0;abc\x07", &tiny);
    assert!(events.is_empty());
    assert_eq!(r.stats.strings_over_budget[StrKind::OscTitle.index()], 1);
    let (events, _) = run_with::<32>(b"\x1b]0;ab\x07", &tiny);
    assert_eq!(events.len(), 1);
    let (events, r) = run_with::<32>(b"\x1b]52;abc\x1b\\", &tiny);
    assert_eq!(
        events,
        [
            Ev::Begin(StreamKind::Osc52),
            Ev::Data(b"ab".to_vec()),
            Ev::Abort(AbortReason::OverBudget)
        ]
    );
    assert_eq!(r.stats.strings_over_budget[StrKind::Osc52.index()], 1);
}

#[test]
fn text_and_utf8() {
    assert_eq!(run32("héllo".as_bytes()).0, [Ev::Text("héllo".into())]);
    assert_eq!(run32(b"\xC2\x9B\x5B\x41").0, [Ev::Text("[A".into())]);
    assert_eq!(run32(b"a\x7fb").0, [Ev::Text("ab".into())]);
    assert_eq!(run32(b"\xE2\x82").0, Vec::<Ev>::new());
    let (events, r) = run32(b"\xE2\x82a");
    assert_eq!(events, [Ev::Text("\u{FFFD}a".into())]);
    assert_eq!(r.stats.replacement_chars, 1);
    assert_eq!(run32(b"\x00\x01").0, [Ev::Control(0), Ev::Control(1)]);
    assert!(run32(b"\x18\x1a").0.is_empty());
}

#[test]
fn high_bytes_in_strings_are_payload_and_in_sequences_cancel() {
    assert_eq!(
        run32(b"\x1b_G\xC4\x9B\x1b\\").0[1],
        Ev::Data(vec![0xC4, 0x9B])
    );
    let (events, r) = run32(b"\x1b[1\xC3\xA9");
    assert_eq!(events, [Ev::Text("é".into())]);
    assert_eq!(r.stats.cancelled_by_high_byte, 1);
    let (events, r) = run32(b"\x1b]0;t\x1b\xC3\xA9");
    assert_eq!(events, [Ev::Text("é".into())]);
    assert_eq!(
        (
            r.stats.strings_cancelled_by_esc,
            r.stats.cancelled_by_high_byte
        ),
        (1, 1)
    );
}
