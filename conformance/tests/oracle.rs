//! The oracle adapter: what libghostty-vt shows, answers and reports, in the harness's terms.

use tililix_conformance::dump::{Colour, Width};
use tililix_conformance::oracle::OracleSubject;
use tililix_conformance::subject::{Subject, SubjectNew};
use tililix_conformance::types::{AnswerPolicy, Level, NormEvent, Size, SubjectConfig};

fn oracle(rows: u16, cols: u16) -> OracleSubject {
    OracleSubject::new(Size::new(rows, cols), &SubjectConfig::default())
}

#[test]
fn text_and_cursor_are_read_back() {
    let mut s = oracle(3, 8);
    s.feed(b"hi\r\nyou");
    let d = s.dump(Level::L0);
    assert_eq!(d.screen[0].text, "hi");
    assert_eq!(d.screen[1].text, "you");
    assert_eq!((d.cursor.row, d.cursor.col), (Some(1), Some(3)));
    assert_eq!(d.screen_key, "Primary");
}

#[test]
fn a_cursor_position_report_is_a_reply_and_replies_drain() {
    let mut s = oracle(3, 8);
    s.feed(b"hi\x1b[6n");
    assert_eq!(s.dump(Level::L0).replies, vec![b"\x1b[1;3R".to_vec()]);
    assert!(s.dump(Level::L0).replies.is_empty());
}

#[test]
fn title_and_pwd_are_state_and_events() {
    let mut s = oracle(3, 8);
    s.feed(b"\x1b]2;hello\x07\x1b]7;file:///tmp\x07");
    let d = s.dump(Level::L0);
    assert_eq!(d.title, "hello");
    assert_eq!(d.pwd, Some(b"file:///tmp".to_vec()));
    assert_eq!(
        d.events,
        vec![
            NormEvent::Title("hello".into()),
            NormEvent::Pwd(b"file:///tmp".to_vec())
        ]
    );
    // The pwd stays after its event was drained.
    assert_eq!(s.dump(Level::L0).pwd, Some(b"file:///tmp".to_vec()));
}

#[test]
fn clipboard_reads_follow_the_policy() {
    let query = b"\x1b]52;c;?\x07";
    let mut deny = oracle(3, 8);
    deny.feed(query);
    assert_eq!(deny.replies(), vec![b"\x1b]52;c;\x07".to_vec()]);

    let mut answer = oracle(3, 8);
    answer.answer_reads(AnswerPolicy::AnswerWith(b"hi".to_vec()));
    answer.feed(query);
    assert_eq!(answer.replies(), vec![b"\x1b]52;c;aGk=\x07".to_vec()]);

    let mut cancel = oracle(3, 8);
    cancel.answer_reads(AnswerPolicy::CancelAll);
    cancel.feed(query);
    assert!(cancel.replies().is_empty());
}

#[test]
fn history_is_logical_lines_and_wraps_are_flagged() {
    let mut s = oracle(2, 3);
    s.feed(b"ab\r\ncd\r\nef");
    let d = s.dump(Level::L0);
    assert_eq!(d.history, vec!["ab".to_owned()]);
    assert_eq!(
        (d.screen[0].text.as_str(), d.screen[1].text.as_str()),
        ("cd", "ef")
    );

    let mut w = oracle(2, 3);
    w.feed(b"abcd");
    let d = w.dump(Level::L0);
    assert!(d.screen[0].wrapped && !d.screen[1].wrapped);
    assert_eq!(d.screen[1].text, "d");
}

#[test]
fn zero_scrollback_keeps_no_history() {
    let cfg = SubjectConfig {
        scrollback: Some(0),
        ..SubjectConfig::default()
    };
    let mut s = OracleSubject::new(Size::new(2, 3), &cfg);
    s.feed(b"a\r\nb\r\nc");
    assert!(s.dump(Level::L0).history.is_empty());
}

#[test]
fn l1_reads_resolved_colours_attributes_links_and_width() {
    let mut s = oracle(1, 6);
    s.feed(b"\x1b[1;38;2;1;2;3;48;2;4;5;6mA\x1b[0m");
    let d = s.dump(Level::L1);
    let a = &d.screen[0].cells[0];
    assert_eq!(
        (a.text.as_str(), a.fg, a.bg, a.attrs),
        ("A", Colour::Rgb(1, 2, 3), Colour::Rgb(4, 5, 6), 1)
    );
    assert_eq!(d.screen[0].cells[1].fg, Colour::Default);

    let mut l = oracle(1, 6);
    l.feed(b"\x1b]8;;http://x.test\x1b\\A\x1b]8;;\x1b\\B");
    let d = l.dump(Level::L1);
    assert_eq!(d.screen[0].cells[0].link, Some(b"http://x.test".to_vec()));
    assert_eq!(d.screen[0].cells[1].link, None);

    let mut w = oracle(1, 4);
    w.feed("\u{4e00}a".as_bytes());
    let cells = &w.dump(Level::L1).screen[0].cells;
    assert_eq!(
        (cells[0].width, cells[1].width, cells[2].width),
        (Width::Wide, Width::SpacerTail, Width::Narrow)
    );
}

#[test]
fn resize_changes_the_reported_size_and_a_zero_size_is_refused() {
    let mut s = oracle(3, 8);
    assert!(s.resize(Size::new(4, 10)).is_ok());
    assert_eq!(s.dump(Level::L0).size, Size::new(4, 10));
    assert!(s.resize(Size::new(0, 5)).is_err());
    assert_eq!(s.size(), Size::new(4, 10));
}

#[test]
fn default_colours_come_from_the_config() {
    let mut s = oracle(3, 8);
    let d = s.dump(Level::L1);
    assert_eq!(d.colours.fg, Some((0xdd, 0xdd, 0xdd)));
    assert_eq!(d.colours.bg, Some((0x11, 0x11, 0x11)));
}

#[test]
fn a_replayed_fresh_subject_reaches_the_same_state() {
    let mut a = oracle(3, 8);
    a.feed(b"one\r\ntwo\x1b]2;t\x07");
    a.resize(Size::new(4, 9)).unwrap();
    a.feed(b"\x1b[1;31mX");
    let mut b = a.fresh();
    a.journal().replay(&mut b);
    let (da, db) = (a.read_state(Level::L1), b.read_state(Level::L1));
    assert_eq!(da, db);
}
