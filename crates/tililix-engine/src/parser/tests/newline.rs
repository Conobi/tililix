//! `text CR LF` splits and stop offsets, and the linear work of the text scan on hostile bytes.
use super::{events32, run_chunks, Rec};
use crate::parser::reference::{self, normalise};
use crate::parser::{Parser, ValidatedLimits};

fn text(n: usize) -> Vec<u8> {
    b"abcdefghijklmnopqrstuvwxyz"
        .iter()
        .copied()
        .cycle()
        .take(n)
        .collect()
}

#[test]
fn every_split_of_text_cr_lf_text_gives_the_events_of_one_feed_and_of_the_reference() {
    // Key mutation: a CR LF after text is dropped, doubled or consumed across a chunk edge.
    for (left, right) in (0..=17).flat_map(|l| (0..=17).map(move |r| (l, r))) {
        let mut input = text(left);
        input.extend_from_slice(b"\r\n");
        input.extend(text(right));
        let whole = events32(&input);
        assert_eq!(
            whole,
            normalise(reference::run::<32>(&input, ValidatedLimits::DEFAULT.get()).0),
            "{left} {right}"
        );
        for cut in 0..=input.len() {
            let (events, parser) =
                run_chunks::<32>(&[&input[..cut], &input[cut..]], &ValidatedLimits::DEFAULT);
            assert_eq!(normalise(events), whole, "{left} {right} cut {cut}");
            assert!(parser.consistent() && parser.is_ground());
        }
    }
}

#[test]
fn a_cr_before_any_other_byte_and_a_stop_after_either_control_stay_exact() {
    // Key mutation: the stop offset after the CR is the offset after the LF.
    for tail in [&b"x"[..], b"\r", b"\x1b[m", b"\n\n"] {
        let input = [b"ab\r".as_slice(), tail].concat();
        assert_eq!(
            events32(&input),
            normalise(reference::run::<32>(&input, ValidatedLimits::DEFAULT.get()).0)
        );
    }
    let input = b"ab\r\ncd";
    for (stop, consumed) in [(1usize, 3usize), (2, 4)] {
        // events: Text, CR, LF, Text
        let mut parser = Parser::new();
        let used = parser.feed(
            input,
            &ValidatedLimits::DEFAULT,
            &mut Rec::stopping_at(stop),
        );
        assert_eq!(used, consumed, "stop at event {stop}");
        let rest = parser.feed(
            &input[used..],
            &ValidatedLimits::DEFAULT,
            &mut Rec::default(),
        );
        assert_eq!(used + rest, input.len());
    }
}

/// Bytes the text scan examined while `bytes` ran in `chunk`-byte feeds, with the events it made.
fn work(bytes: &[u8], chunk: usize) -> (u64, usize) {
    crate::parser::text::SCANNED_BYTES.with(|c| c.set(0));
    let mut rec = Rec::default();
    let mut parser = Parser::new();
    for c in bytes.chunks(chunk) {
        parser.feed(c, &ValidatedLimits::DEFAULT, &mut rec);
    }
    (
        crate::parser::text::SCANNED_BYTES.with(|c| c.get()),
        rec.events.len(),
    )
}

#[test]
fn text_scan_work_is_linear_and_the_event_count_is_the_bytewise_one() {
    // Hard bound: bytes examined <= 2 x input, and the events of feeding the same bytes one at a time (text runs aside).
    let n = 64 << 10;
    let modes: [(&str, Vec<u8>); 5] = [
        ("cr", vec![b'\r'; n]),
        ("crlf_cr", b"\r\n\r".repeat(n / 3)),
        ("ff", vec![0xFF; n]),
        ("alt", [0xFFu8, b'a'].repeat(n / 2)),
        ("one_bad", {
            let mut v = vec![b'a'; n];
            v[n / 2] = 0xFF;
            v
        }),
    ];
    for (name, bytes) in modes {
        let (scanned, events) = work(&bytes, 4096);
        // Fed byte by byte every text byte is its own event, so a mode with text compares to its chunk count.
        let bytewise = if name == "one_bad" {
            bytes.len().div_ceil(4096) + 1
        } else {
            work(&bytes, 1).1
        };
        assert!(
            scanned <= 2 * bytes.len() as u64,
            "{name}: {scanned} bytes scanned for {} input bytes",
            bytes.len()
        );
        assert_eq!(events, bytewise, "{name}");
    }
}
