use crate::effects::{Answer, DrainBudget, Effects, FileAnswer};
use crate::engine::facade::tests::{graphics_engine, text, READ};
use proptest::prelude::*;

/// The host loop of the contract: keep the unconsumed bytes while suspended, answer or cancel, feed again.
fn run(chunks: &[&[u8]], answer: bool) -> (Vec<String>, Vec<u8>, usize) {
    let mut e = graphics_engine(4, 10);
    let mut fx = Effects::new(DrainBudget::DEFAULT);
    for chunk in chunks {
        let mut rest: &[u8] = chunk;
        loop {
            let f = e.feed(rest, &mut fx);
            rest = &rest[f.consumed..];
            match f.suspended {
                Some(id) if answer => {
                    assert!(e.m.answer(id, Answer::File(FileAnswer::Failed), &mut fx));
                }
                Some(id) => {
                    assert!(e.m.cancel(id, &mut fx));
                }
                None => break,
            }
            if rest.is_empty() {
                break;
            }
        }
    }
    assert_eq!(e.wiring_stats().spurious_stops, 0);
    let replies: Vec<u8> = e.replies().flatten().copied().collect();
    (text(&e), replies, e.outstanding().count())
}

const PIECES: [&[u8]; 6] = [
    b"ab",
    b"\x1b[c",
    READ,
    b"\x1b[?1049h",
    b"\r\n",
    b"\xe4\xb8\x96",
];

proptest! {
    #[test]
    fn feed_loop_equals_single_feed(
        pieces in prop::collection::vec(0usize..6, 0..20),
        cuts in prop::collection::vec(0usize..400, 0..6),
        answer in any::<bool>(),
    ) {
        let bytes: Vec<u8> = pieces.iter().flat_map(|i| PIECES[*i].iter().copied()).collect();
        let whole = run(&[&bytes], answer);
        let mut points: Vec<usize> = cuts.iter().map(|c| c % (bytes.len() + 1)).collect();
        points.sort_unstable();
        let mut chunks: Vec<&[u8]> = Vec::new();
        let mut at = 0;
        for p in points {
            chunks.push(&bytes[at..p]);
            at = p;
        }
        chunks.push(&bytes[at..]);
        prop_assert_eq!(run(&chunks, answer), whole);
    }
}
