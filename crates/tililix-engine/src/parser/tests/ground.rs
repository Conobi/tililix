//! Ground state: text runs, the UTF-8 policy (Unicode maximal subparts), C1 removal, C0 controls.

use super::{csi_ev, events32, run_chunks, stats32, text, Rec};
use crate::parser::reference::{normalise, Ev};
use crate::parser::{Event, Flow, Parser, Sink, ValidatedLimits};

fn oracle(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes)
        .chars()
        .filter(|c| !('\u{80}'..='\u{9f}').contains(c))
        .collect()
}

/// A trailing LF flushes a cut scalar as U+FFFD, exactly like the oracle's end of input.
fn ours(bytes: &[u8]) -> String {
    let mut input = bytes.to_vec();
    input.push(b'\n');
    let mut out = String::new();
    for event in events32(&input) {
        match event {
            Ev::Text(t) => out.push_str(&t),
            Ev::Control(10) => {}
            other => panic!("unexpected {other:?} for {bytes:?}"),
        }
    }
    out
}

fn for_each_string(alphabet: &[u8], len: usize, f: &mut dyn FnMut(&[u8])) {
    let mut idx = vec![0usize; len];
    loop {
        let bytes: Vec<u8> = idx.iter().map(|&i| alphabet[i]).collect();
        f(&bytes);
        let mut pos = len;
        loop {
            if pos == 0 {
                return;
            }
            pos -= 1;
            idx[pos] += 1;
            if idx[pos] < alphabet.len() {
                break;
            }
            idx[pos] = 0;
        }
    }
}

#[test]
fn utf8_matches_lossy_oracle_exhaustive() {
    let mut alphabet = vec![b'a'];
    alphabet.extend(0x80..=0xFFu8);
    for len in 1..=3 {
        for_each_string(&alphabet, len, &mut |bytes| {
            assert_eq!(ours(bytes), oracle(bytes), "{bytes:02x?}")
        });
    }
    let reps = [
        0x41, 0x80, 0x8F, 0x90, 0x9F, 0xA0, 0xBF, 0xC2, 0xE0, 0xED, 0xF0, 0xF4, 0xFF,
    ];
    for lead in 0xF0..=0xF4u8 {
        for a in reps {
            for b in reps {
                for c in reps {
                    let bytes = [lead, a, b, c];
                    assert_eq!(ours(&bytes), oracle(&bytes), "{bytes:02x?}");
                }
            }
        }
    }
}

#[test]
fn utf8_split_at_every_offset() {
    let corpus: [&[u8]; 5] = [
        "héllo wörld €uro 😀 end".as_bytes(),
        b"\xE2\x82\xAC\xF0\x9F\x98\x80",
        b"a\xE2\x82b\xF0\x9Fc\xC3",
        b"\xF4\x90\x80\x80\xED\xA0\x80\xC0\x80\xE0\x80\x80",
        b"ab\xC2\x85cd\xC2\x9F\xC2\xA0",
    ];
    let lim = ValidatedLimits::DEFAULT;
    for bytes in corpus {
        let (whole_events, whole) = run_chunks::<32>(&[bytes], &lim);
        let whole_events = normalise(whole_events);
        for cut in 0..=bytes.len() {
            let (events, parser) = run_chunks::<32>(&[&bytes[..cut], &bytes[cut..]], &lim);
            assert_eq!(normalise(events), whole_events, "{bytes:02x?} cut at {cut}");
            assert_eq!(parser, whole);
            assert_eq!(
                parser.stats().replacement_chars,
                whole.stats().replacement_chars
            );
        }
        if bytes.len() <= 12 {
            for i in 0..=bytes.len() {
                for j in i..=bytes.len() {
                    let (events, parser) =
                        run_chunks::<32>(&[&bytes[..i], &bytes[i..j], &bytes[j..]], &lim);
                    assert_eq!(normalise(events), whole_events, "{bytes:02x?} cuts {i} {j}");
                    assert_eq!(parser, whole);
                }
            }
        }
    }
}

#[test]
fn a_scalar_cut_by_the_end_of_a_feed_is_completed_by_the_next() {
    let (events, parser) = run_chunks::<32>(&[b"\xF0\x9F\x98", b"\x80"], &ValidatedLimits::DEFAULT);
    assert_eq!(events, [text("😀")]);
    assert_eq!(parser.stats().replacement_chars, 0);
}

#[test]
fn a_cut_scalar_followed_by_a_byte_that_cannot_continue_gives_one_replacement() {
    for follower in [&b"a"[..], b"\x1b[A", b"\n", b"\x7f", b"\xC3\xA9", b"\xF0"] {
        let mut input = b"\xE2\x82".to_vec();
        input.extend_from_slice(follower);
        let stats = stats32(&input);
        assert!(stats.replacement_chars >= 1, "{follower:?}");
    }
    let events = events32(b"\xE2\x82\x1b[A");
    assert_eq!(events, [text("\u{FFFD}"), csi_ev(&[], b'A')]);
    assert_eq!(stats32(b"\xE2\x82\x1b[A").replacement_chars, 1);
}

#[test]
fn c1_scalars_are_removed_from_text_and_run_boundaries_do_not_matter() {
    assert_eq!(
        events32("a\u{80}b\u{9f}c\u{a0}d".as_bytes()),
        [text("abc\u{a0}d")]
    );
    assert!(events32("\u{85}".as_bytes()).is_empty());
    let (events, _) = run_chunks::<32>(&[b"x\xC2", b"\x9By"], &ValidatedLimits::DEFAULT);
    assert_eq!(normalise(events), [text("xy")]);
}

#[test]
fn c2_9b_5b_41_prints_bracket_a_and_starts_no_csi() {
    assert_eq!(events32(b"\xC2\x9B\x5B\x41"), [text("[A")]);
}

#[test]
fn c0_controls_del_and_interrupts_in_ground() {
    assert_eq!(
        events32(b"\x00\x01\x02\x07\x08\x09\x0a\x0d\x0e\x0f"),
        [0u8, 1, 2, 7, 8, 9, 10, 13, 14, 15].map(Ev::Control)
    );
    assert_eq!(events32(b"a\x7fb"), [text("ab")]);
    assert_eq!(events32(b"a\x18b\x1ac"), [text("abc")]);
    assert_eq!(events32(b"\x7f\x7f"), Vec::<Ev>::new());
}

struct Pointers<'a> {
    input: &'a [u8],
    runs: usize,
    borrowed: usize,
}

impl Sink for Pointers<'_> {
    fn event(&mut self, event: Event<'_>) -> Flow {
        if let Event::Text(t) = event {
            self.runs += 1;
            let start = t.as_bytes().as_ptr() as usize;
            let base = self.input.as_ptr() as usize;
            if start >= base && start + t.len() <= base + self.input.len() {
                self.borrowed += 1;
            }
        }
        Flow::Continue
    }
}

#[test]
fn a_text_run_is_one_event_that_borrows_the_input() {
    let mut input = Vec::new();
    for _ in 0..100 {
        input.extend_from_slice(&[b'x'; 80]);
        input.extend_from_slice(b"\r\n");
    }
    let mut sink = Pointers {
        input: &input,
        runs: 0,
        borrowed: 0,
    };
    assert_eq!(
        Parser::new().feed(&input, &ValidatedLimits::DEFAULT, &mut sink),
        input.len()
    );
    assert_eq!((sink.runs, sink.borrowed), (100, 100));
}

#[test]
fn a_stop_inside_a_run_returns_the_end_of_the_piece() {
    let input = b"ab\xC2\x85cd";
    let mut parser = Parser::new();
    let mut first = Rec::stopping_at(0);
    let consumed = parser.feed(input, &ValidatedLimits::DEFAULT, &mut first);
    assert_eq!(
        (consumed, first.events.as_slice()),
        (2, [text("ab")].as_slice())
    );
    let mut rest = Rec::default();
    assert_eq!(
        parser.feed(&input[consumed..], &ValidatedLimits::DEFAULT, &mut rest),
        4
    );
    assert_eq!(rest.events, [text("cd")]);
}
