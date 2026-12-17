//! The engine as a conformance subject, alone and against the oracle on small scripts.

use tililix_conformance::engine::EngineSubject;
use tililix_conformance::oracle::OracleSubject;
use tililix_conformance::subject::{Subject, SubjectNew};
use tililix_conformance::types::{AnswerPolicy, Level, Size, SubjectConfig};

fn sub(rows: u16, cols: u16) -> EngineSubject {
    EngineSubject::new(Size::new(rows, cols), &SubjectConfig::default())
}

fn oracle(rows: u16, cols: u16) -> OracleSubject {
    OracleSubject::new(Size::new(rows, cols), &SubjectConfig::default())
}

const DA1: &[u8] = b"\x1b[?62;1;6;22;52c";

#[test]
fn replies_keep_their_boundaries() {
    let mut s = sub(4, 10);
    s.feed(b"\x1b[c\x1b[5n");
    assert_eq!(s.replies(), vec![DA1.to_vec(), b"\x1b[0n".to_vec()]);
}

#[test]
fn a_clipboard_read_is_answered_by_the_policy_and_in_order() {
    let mut s = sub(4, 10);
    s.answer_reads(AnswerPolicy::Deny);
    s.feed(b"\x1b[c\x1b]52;c;?\x07\x1b[c");
    assert_eq!(s.replies().concat(), [DA1, b"\x1b]52;c;\x07", DA1].concat());
    let mut t = sub(4, 10);
    t.answer_reads(AnswerPolicy::AnswerWith(b"hi".to_vec()));
    t.feed(b"\x1b]52;c;?\x07");
    assert_eq!(t.replies().concat(), b"\x1b]52;c;aGk=\x07");
}

#[test]
fn events_are_normalised_like_the_oracles() {
    let script =
        b"\x07\x1b]2;t\x07\x1b]7;file:///a\x07\x1b]9;hello\x07\x1b]9;4;1;50\x07\x1b]52;c;aGk=\x07";
    let (mut e, mut o) = (sub(4, 10), oracle(4, 10));
    e.feed(script);
    o.feed(script);
    assert_eq!(e.dump(Level::L0).events, o.dump(Level::L0).events);
}

#[test]
fn l0_and_l1_dumps_of_a_known_screen_have_the_expected_cells() {
    let mut s = sub(4, 10);
    s.feed("\x1b[1;31mx\x1b[0m\u{4e16}\x1b]8;;http://a\x07l\x1b]8;;\x07".as_bytes());
    let d = s.dump(Level::L1);
    let row = &d.screen[0];
    assert_eq!(row.text, "x\u{4e16}l");
    assert_eq!(row.cells[0].text, "x");
    assert!(row.cells[0].attrs & 1 != 0, "bold");
    assert_eq!(row.cells[3].link.as_deref(), Some(&b"http://a"[..]));
}

#[test]
fn history_lines_join_soft_wraps_and_trim() {
    let bytes: Vec<u8> = (0..12)
        .flat_map(|i| format!("{:<9}wrapped{i}\r\n", i).into_bytes())
        .collect();
    let (mut e, mut o) = (sub(3, 5), oracle(3, 5));
    e.feed(&bytes);
    o.feed(&bytes);
    assert_eq!(e.dump(Level::L1).history, o.dump(Level::L1).history);
}

#[test]
fn fresh_replays_the_journal_to_the_same_state_for_l2_probes() {
    let mut s = sub(4, 10);
    s.feed(b"abc\x1b[2;3Hdef");
    let mut f = s.fresh();
    f.feed(b"abc\x1b[2;3Hdef");
    assert_eq!(s.dump(Level::L2), f.dump(Level::L2));
}

#[test]
fn resize_refusal_leaves_the_subject_unchanged() {
    let mut s = sub(4, 10);
    s.feed(b"abc");
    let before = s.dump(Level::L1);
    assert_eq!(s.resize(Size::new(65535, 65535)), Err(()));
    assert_eq!((s.size(), s.dump(Level::L1)), (Size::new(4, 10), before));
}

#[test]
fn the_engine_subject_equals_the_oracle_on_a_plain_text_stream() {
    let (mut e, mut o) = (sub(4, 10), oracle(4, 10));
    e.feed(b"hello\r\nworld");
    o.feed(b"hello\r\nworld");
    assert_eq!(e.dump(Level::L1), o.dump(Level::L1));
}
