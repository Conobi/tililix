//! The collector alone: parameters, intermediates, leader, colons and the fast-path scan.

use crate::parser::csi::{fast_len, CsiBuf, Phase, Refusal};
use crate::parser::{Leader, SepSet};

fn collect<const P: usize>(bytes: &[u8], dcs: bool) -> (CsiBuf<P>, Result<Phase, Refusal>) {
    let mut buf = CsiBuf::<P>::new();
    let mut phase = Phase::Entry;
    for &b in bytes {
        match buf.push(b, phase, dcs) {
            Ok(next) => phase = next,
            Err(r) => return (buf, Err(r)),
        }
    }
    (buf, Ok(phase))
}

fn params<const P: usize>(bytes: &[u8]) -> Vec<u16> {
    let (buf, result) = collect::<P>(bytes, false);
    assert!(result.is_ok(), "{bytes:?}");
    buf.params_slice().to_vec()
}

#[test]
fn parameter_shapes() {
    assert_eq!(params::<32>(b""), Vec::<u16>::new());
    assert_eq!(params::<32>(b";"), [0, 0]);
    assert_eq!(params::<32>(b"0"), [0]);
    assert_eq!(params::<32>(b";;;"), [0, 0, 0, 0]);
    assert_eq!(params::<32>(b"1;2"), [1, 2]);
    assert_eq!(params::<32>(b"1;"), [1, 0]);
    assert_eq!(params::<32>(b"12;345;6"), [12, 345, 6]);
}

#[test]
fn values_saturate_at_u16_max() {
    assert_eq!(params::<32>(b"99999999999999"), [65535]);
    assert_eq!(params::<32>(&[b'7'; 40]), [65535]);
    assert_eq!(params::<32>(b"65535;65536"), [65535, 65535]);
}

#[test]
fn accumulation_never_overflows_exhaustively() {
    for start in 0..=u16::MAX {
        for digit in 0..=9u8 {
            let mut buf = CsiBuf::<4>::new();
            buf.set_first_param(start);
            buf.push(b'0' + digit, Phase::Param, false).unwrap();
            let wide = (u32::from(start) * 10 + u32::from(digit)).min(65535);
            assert_eq!(u32::from(buf.params_slice()[0]), wide);
        }
    }
}

#[test]
fn thirty_two_parameters_fit_and_the_thirty_third_refuses() {
    let thirty_two = vec![b';'; 31];
    let (buf, result) = collect::<32>(&thirty_two, false);
    assert!(result.is_ok());
    assert_eq!(buf.params_slice().len(), 32);
    let (_, refused) = collect::<32>(&[b';'; 32], false);
    assert_eq!(refused.err(), Some(Refusal::Params));
    let (_, refused) = collect::<3>(b"1;2;3;4", false);
    assert_eq!(refused.err(), Some(Refusal::Params));
    assert_eq!(collect::<3>(b"1;2;3", false).1.ok(), Some(Phase::Param));
}

#[test]
fn two_intermediates_fit_and_the_third_refuses() {
    let (buf, result) = collect::<32>(b" !", false);
    assert_eq!(result.ok(), Some(Phase::Inter));
    assert_eq!(buf.inter_slice(), b" !");
    assert_eq!(
        collect::<32>(b" !\"", false).1.err(),
        Some(Refusal::Intermediates)
    );
}

#[test]
fn leader_and_order_rules() {
    let (buf, result) = collect::<32>(b"?1", false);
    assert!(result.is_ok());
    assert_eq!(buf.leader, Some(Leader::Question));
    for bad in [&b"??"[..], b"1?", b";?", b" ?", b" 1", b"1 2", b"?;?"] {
        assert_eq!(
            collect::<32>(bad, false).1.err(),
            Some(Refusal::Malformed),
            "{bad:?}"
        );
    }
    assert!(
        collect::<32>(b"1 ", false).1.is_ok(),
        "an intermediate after a parameter is legal"
    );
}

#[test]
fn colon_bits_follow_the_gaps() {
    let (buf, result) = collect::<32>(b"38:2::1:2:3", false);
    assert!(result.is_ok());
    assert_eq!(buf.params_slice(), [38, 2, 0, 1, 2, 3]);
    assert_eq!(buf.colons, 0b11111);
    assert!(SepSet(buf.colons).is_colon(4) && !SepSet(buf.colons).is_colon(5));
    let (mixed, _) = collect::<32>(b"1;2:3;4", false);
    assert_eq!(mixed.colons, 0b10);
}

#[test]
fn colons_are_legal_only_before_an_m() {
    let plain = collect::<32>(b"1:2", false).0;
    assert!(plain.colon_ok(b'm'));
    assert!(!plain.colon_ok(b'H'));
    let led = collect::<32>(b"?1:2", false).0;
    assert!(led.colon_ok(b'm') && !led.colon_ok(b'h'));
    let inter = collect::<32>(b"1:2 ", false).0;
    assert!(inter.colon_ok(b'm') && !inter.colon_ok(b'q'));
    assert!(collect::<32>(b"1;2", false).0.colon_ok(b'H'));
}

#[test]
fn a_dcs_header_refuses_colons_and_leaders() {
    assert_eq!(
        collect::<32>(b"1:2", true).1.err(),
        Some(Refusal::Malformed)
    );
    assert_eq!(collect::<32>(b"?", true).1.err(), Some(Refusal::Malformed));
    assert!(collect::<32>(b"1;2 ", true).1.is_ok());
}

#[test]
fn fast_len_accepts_only_plain_complete_sequences() {
    assert_eq!(fast_len(b"1;2m"), Some(3));
    assert_eq!(fast_len(b"m"), Some(0));
    assert_eq!(fast_len(b" q"), Some(1));
    assert_eq!(fast_len(b"?25h tail"), Some(3));
    for not_plain in [
        &b"1;2"[..],
        b"",
        b"1\n2m",
        b"1\x1b[m",
        b"\xC3m",
        b"1\x7fm",
        b"1\x18m",
    ] {
        assert_eq!(fast_len(not_plain), None, "{not_plain:?}");
    }
}
