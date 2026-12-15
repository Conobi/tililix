//! The minimiser keeps whole sequences and respects its time budget.

use std::time::Duration;

use tililix_conformance::ddmin::ddmin;

#[test]
fn it_reduces_to_the_units_the_predicate_needs() {
    let input = b"aaaa\x1b[1mXbbbb\x1b[2mYcccc";
    let out = ddmin(input, Duration::from_secs(10), &mut |b| {
        b.contains(&b'X') && b.contains(&b'Y')
    });
    assert_eq!(out.bytes, b"XY");
    assert!(!out.timed_out);
}

#[test]
fn a_sequence_is_never_cut_in_two() {
    let input = b"ab\x1b[38;2;1;2;3mcd\xc3\xa9ef";
    let out = ddmin(input, Duration::from_secs(10), &mut |b| {
        b.windows(4).any(|w| w == b"\x1b[38")
    });
    assert_eq!(out.bytes, b"\x1b[38;2;1;2;3m");
    let utf8 = ddmin(input, Duration::from_secs(10), &mut |b| {
        b.contains(&0xc3) || b.contains(&0xa9)
    });
    assert_eq!(utf8.bytes, "\u{e9}".as_bytes());
}

#[test]
fn a_zero_budget_returns_the_input_and_says_it_timed_out() {
    let out = ddmin(b"abc", Duration::ZERO, &mut |_| true);
    assert_eq!(out.bytes, b"abc");
    assert!(out.timed_out);
}

#[test]
fn an_input_that_does_not_fail_is_returned_unchanged() {
    let out = ddmin(b"abc", Duration::from_secs(1), &mut |_| false);
    assert_eq!(out.bytes, b"abc");
}
