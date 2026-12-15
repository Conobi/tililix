//! The interceptor answers checksum requests between two bytes of the stream, in order, and
//! changes nothing else.

use tililix_conformance::intercept::{ChecksumSource, Interceptor, RawRect};
use tililix_conformance::oracle::OracleSubject;
use tililix_conformance::subject::{Subject, SubjectNew};
use tililix_conformance::types::{Level, Size, SubjectConfig};

/// Answers with a value that proves what it was asked, and logs the requests.
#[derive(Default)]
struct Fake {
    asked: Vec<(RawRect, u8)>,
}

impl ChecksumSource<OracleSubject> for Fake {
    fn checksum(&mut self, subject: &mut OracleSubject, rect: RawRect, flags: u8) -> u16 {
        self.asked.push((rect, flags));
        // The screen text at the moment of the request, folded into the answer.
        subject.read_state(Level::L0).screen[0]
            .text
            .bytes()
            .map(u16::from)
            .sum()
    }
}

fn subject() -> OracleSubject {
    OracleSubject::new(Size::new(3, 20), &SubjectConfig::default())
}

fn run(chunks: &[&[u8]]) -> (OracleSubject, Fake, Vec<Vec<u8>>) {
    let (mut s, mut src, mut ic) = (subject(), Fake::default(), Interceptor::new(23));
    let mut replies = Vec::new();
    for c in chunks {
        replies.extend(ic.process(&mut s, c, &mut src));
    }
    replies.extend(ic.finish(&mut s));
    (s, src, replies)
}

#[test]
fn a_request_is_answered_after_the_bytes_before_it() {
    let (s, src, replies) = run(&[b"ab\x1b[7;1;1;2;1;5*ycd"]);
    // "ab" was on screen when asked: 97 + 98 = 195 = 0x00C3.
    assert_eq!(replies, vec![b"\x1bP7!~00C3\x1b\\".to_vec()]);
    assert_eq!(
        src.asked,
        vec![(
            RawRect {
                top: 1,
                left: 2,
                bottom: 1,
                right: 5
            },
            23
        )]
    );
    let mut s = s;
    assert_eq!(s.read_state(Level::L0).screen[0].text, "abcd");
}

#[test]
fn other_replies_keep_their_place() {
    let (_, _, replies) = run(&[b"x\x1b[6n\x1b[1;1;1;1;1;1*y"]);
    assert_eq!(replies.len(), 2);
    assert_eq!(replies[0], b"\x1b[1;2R".to_vec());
    assert!(replies[1].starts_with(b"\x1bP1!~"));
}

#[test]
fn the_stream_the_subject_sees_is_the_same_split_anywhere() {
    let stream: &[u8] = b"ab\x1b[2;1;1;1;1;3*ycd\x1b[3#y\x1b[1;1;1;1;1;2*yef";
    let whole = run(&[stream]);
    let bytes: Vec<&[u8]> = stream.chunks(1).collect();
    let single = run(&bytes);
    assert_eq!(whole.2, single.2);
    assert_eq!(whole.1.asked, single.1.asked);
    let (mut a, mut b) = (whole.0, single.0);
    assert_eq!(a.read_state(Level::L1), b.read_state(Level::L1));
}

#[test]
fn xtchecksum_sets_the_flags_and_a_reset_restores_the_default() {
    let (_, src, _) = run(&[b"\x1b[3#y\x1b[1;1;1;1;1;1*y\x1bc\x1b[1;1;1;1;1;1*y"]);
    assert_eq!(
        src.asked.iter().map(|a| a.1).collect::<Vec<_>>(),
        vec![3, 23]
    );
    let (_, src, _) = run(&[b"\x1b[3#y\x1b[!p\x1b[1;1;1;1;1;1*y"]);
    assert_eq!(src.asked[0].1, 23);
}

#[test]
fn request_text_in_a_string_payload_is_not_a_request() {
    let (mut s, src, replies) = run(&[b"\x1b]0;[1;1;1;1;1;1*y\x07z"]);
    assert!(src.asked.is_empty() && replies.is_empty());
    assert_eq!(s.read_state(Level::L0).screen[0].text, "z");
}

#[test]
fn an_escape_inside_a_string_cancels_it_so_the_request_is_real() {
    // ESC leaves any string state (the VT500 "anywhere" transition), as every terminal does.
    let (mut s, src, replies) = run(&[b"\x1b]0;a\x1b[1;1;1;1;1;1*y\x07z"]);
    assert_eq!(src.asked.len(), 1);
    assert_eq!(replies.len(), 1);
    assert_eq!(s.read_state(Level::L0).screen[0].text, "z");
}

#[test]
fn a_partial_sequence_waits_and_the_rest_is_flushed_by_finish() {
    let (mut s, _, _) = run(&[b"ab\x1b[3"]);
    assert_eq!(s.read_state(Level::L0).screen[0].text, "ab");
    let (_, src, replies) = run(&[b"ab\x1b[1;1;1;1;1;", b"2*y"]);
    assert_eq!(replies.len(), 1);
    assert_eq!(
        src.asked[0].0,
        RawRect {
            top: 1,
            left: 1,
            bottom: 1,
            right: 2
        }
    );
}

#[test]
fn omitted_rectangle_parameters_stay_zero_for_the_source_to_default() {
    let (_, src, _) = run(&[b"\x1b[9;1;;;;*y"]);
    assert_eq!(
        src.asked[0].0,
        RawRect {
            top: 0,
            left: 0,
            bottom: 0,
            right: 0
        }
    );
}
