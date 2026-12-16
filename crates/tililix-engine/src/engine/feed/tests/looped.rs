use super::script::Scripted;
use crate::effects::{Answer, DrainBudget, Effects, FileAnswer};
use crate::engine::{Engine, EngineConfig};
use crate::storage::Size;
use proptest::prelude::*;

/// The host loop of the contract: keep the unconsumed bytes while suspended, answer, feed again.
fn run(chunks: &[&[u8]], answer: bool) -> (String, Vec<u8>, usize) {
    let mut e = Engine::with_config(EngineConfig::new(Size { rows: 4, cols: 10 })).expect("engine");
    let mut fx = Effects::new(DrainBudget::DEFAULT);
    let mut s = Scripted::default();
    for chunk in chunks {
        let mut rest: &[u8] = chunk;
        loop {
            let f = e.feed_with(&mut s, rest, &mut fx);
            rest = &rest[f.consumed..];
            match f.suspended {
                Some(id) if answer => {
                    assert!(e
                        .m
                        .answer(&mut s, id, Answer::File(FileAnswer::Failed), &mut fx));
                }
                Some(id) => {
                    assert!(e.m.cancel(&mut s, id, &mut fx));
                }
                None => break,
            }
            if rest.is_empty() {
                break;
            }
        }
    }
    let replies: Vec<u8> = e.replies().flatten().copied().collect();
    (s.log, replies, e.outstanding().count())
}

// `prop_oneof!` expands to proptest's boxed union, which the crate's disallowed-types lint names.
#[allow(
    clippy::disallowed_types,
    reason = "proptest's prop_oneof! builds a TupleUnion"
)]
fn byte() -> impl Strategy<Value = u8> {
    prop_oneof![
        6 => 0x20u8..0x7f,
        2 => Just(0x07u8),
        2 => Just(0x05u8),
        1 => Just(0x1bu8),
        1 => 0xC2u8..0xE0,
        1 => 0x80u8..0xC0,
    ]
}

proptest! {
    #[test]
    fn feed_loop_equals_single_feed(
        bytes in prop::collection::vec(byte(), 0..300),
        cuts in prop::collection::vec(0usize..300, 0..6),
        answer in any::<bool>(),
    ) {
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
