//! The harness-only DECRQCRA switch: libghostty answers a rectangle checksum only once
//! `Terminal::enable_xt_checksum` ran, and with the XTCHECKSUM bits it was given.
#![cfg(feature = "oracle-checksum")]

use tililix_vt::callbacks::Replies;
use tililix_vt::Terminal;

/// `CSI 1;1;1;1;1;5 * y`: request id 1, page 1, rectangle rows 1..=1, columns 1..=5.
const QUERY: &[u8] = b"\x1b[1;1;1;1;1;5*y";

fn replies_after(term: &mut Terminal, bytes: &[u8]) -> Vec<Vec<u8>> {
    term.feed(bytes);
    let mut out = Replies::default();
    term.drain_write_pty_into(&mut out);
    out.iter().map(<[u8]>::to_vec).collect()
}

#[test]
fn decrqcra_is_ignored_until_enabled() {
    let mut term = Terminal::new(3, 10, 100).expect("terminal");
    term.feed(b"hello");
    assert!(replies_after(&mut term, QUERY).is_empty());
}

#[test]
fn decrqcra_answers_with_the_requested_calculation() {
    let mut term = Terminal::new(3, 10, 100).expect("terminal");
    // 23 = positive + no attributes + no trim + full codepoints, as esctest2 expects.
    term.enable_xt_checksum(23).expect("enable");
    term.feed(b"hello");
    // "hello" sums to 0x214 and the extension does not negate it.
    assert_eq!(
        replies_after(&mut term, QUERY),
        vec![b"\x1bP1!~0214\x1b\\".to_vec()]
    );
}

#[test]
fn an_extension_above_31_is_refused() {
    let mut term = Terminal::new(3, 10, 100).expect("terminal");
    assert!(term.enable_xt_checksum(32).is_err());
}
