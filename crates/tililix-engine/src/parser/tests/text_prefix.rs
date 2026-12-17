//! Text events carry the scanned prefix; the event stream is otherwise the one the reference machine gives.

use super::{events32, run_chunks, Rec};
use crate::parser::{Event, Flow, Parser, Sink, ValidatedLimits};
use crate::unicode::printable_ascii_prefix;
use proptest::prelude::*;

/// `(text, trusted prefix length, c1 cut flag unused)` of every text event.
#[derive(Default)]
struct Pieces(Vec<(String, usize)>);

impl Sink for Pieces {
    fn event(&mut self, event: Event<'_>) -> Flow {
        if let Event::Text(t) = event {
            assert!(t
                .printable()
                .as_bytes()
                .iter()
                .all(|b| (0x20..=0x7E).contains(b)));
            assert!(t.as_bytes().starts_with(t.printable().as_bytes()));
            assert_eq!(t.printable().len() + t.tail().len(), t.len());
            self.0.push((t.as_str().to_owned(), t.printable().len()));
        }
        Flow::Continue
    }
}

fn pieces(bytes: &[u8]) -> Vec<(String, usize)> {
    let mut sink = Pieces::default();
    Parser::new().feed(bytes, &ValidatedLimits::DEFAULT, &mut sink);
    sink.0
}

#[test]
fn the_first_piece_carries_the_whole_ascii_prefix_and_later_pieces_carry_none() {
    // Key mutation: the C1 scan is skipped when `maybe_c1` is set (the C1 scalar then stays in the text).
    assert_eq!(pieces(b"abc"), [("abc".into(), 3)]);
    assert_eq!(
        pieces("abc\u{e9}def".as_bytes()),
        [("abc\u{e9}def".into(), 3)]
    );
    assert_eq!(pieces("\u{e9}".as_bytes()), [("\u{e9}".into(), 0)]);
    assert_eq!(
        pieces(b"abc\xC2\x85def"),
        [("abc".into(), 3), ("def".into(), 0)]
    );
    assert_eq!(pieces(b"\xC2\x85abc"), [("abc".into(), 0)]);
    assert_eq!(pieces(b"\xC2\x85\xC2\x9Fx"), [("x".into(), 0)]);
    assert_eq!(
        pieces(b"ab\xFFcd"),
        [("ab".into(), 2), ("\u{FFFD}".into(), 0), ("cd".into(), 0)]
    );
    assert_eq!(
        pieces("a\u{b0}b\u{a3}".as_bytes()),
        [("a\u{b0}b\u{a3}".into(), 1)],
        "0xC2 punctuation is not C1"
    );
    assert_eq!(pieces(b"ab\x1b[1mcd"), [("ab".into(), 2), ("cd".into(), 2)]);
}

#[test]
fn a_scalar_cut_at_the_input_end_after_an_ascii_prefix_is_held_and_finished() {
    let mut parser = Parser::new();
    let mut sink = Pieces::default();
    parser.feed(b"ab\xE2\x82", &ValidatedLimits::DEFAULT, &mut sink);
    assert_eq!(sink.0, [("ab".into(), 2)]);
    parser.feed(b"\xACz", &ValidatedLimits::DEFAULT, &mut sink);
    assert_eq!(sink.0[1], ("\u{20AC}".into(), 0));
    assert_eq!(sink.0[2], ("z".into(), 1));
}

#[test]
fn stop_offsets_on_the_first_and_on_a_later_piece_are_exact() {
    let input = b"abc\xC2\x85def";
    for (stop, consumed) in [(0usize, 3usize), (1, 8)] {
        let lim = ValidatedLimits::DEFAULT;
        let mut parser = Parser::new();
        let mut rec = Rec::stopping_at(stop);
        let used = parser.feed(input, &lim, &mut rec);
        assert_eq!(used, consumed, "stop at piece {stop}");
        let mut rest = Rec::default();
        parser.feed(&input[used..], &lim, &mut rest);
        let mut whole = Vec::new();
        whole.extend(rec.events);
        whole.extend(rest.events);
        assert_eq!(crate::parser::reference::normalise(whole), events32(input));
    }
}

proptest! {
    #[test]
    #[allow(clippy::disallowed_types, reason = "proptest's prop_oneof! builds std::sync::Arc")]
    fn prefixes_are_printable_lower_bounds_and_the_stream_equals_the_reference(
        bytes in proptest::collection::vec(prop_oneof![
            4 => 0x20u8..0x7F, 1 => 0x80u8..=0xFF, 1 => Just(0xC2u8), 1 => 0x80u8..0xA0, 1 => 0u8..0x20,
        ], 0..80),
        cut in 0usize..80,
    ) {
        let mut sink = Pieces::default();
        let mut parser = Parser::new();
        parser.feed(&bytes, &ValidatedLimits::DEFAULT, &mut sink);
        for (text, prefix) in &sink.0 {
            prop_assert!(*prefix <= printable_ascii_prefix(text.as_bytes()));
        }
        let cut = cut.min(bytes.len());
        let (a, b) = bytes.split_at(cut);
        let (events, _) = run_chunks::<32>(&[a, b], &ValidatedLimits::DEFAULT);
        prop_assert_eq!(crate::parser::reference::normalise(events), events32(&bytes));
    }
}
