use crate::clipboard::{ClipboardPolicy, ReadPolicy};
use crate::effects::{Answer, ClipboardContents, DrainBudget, Effects, RequestId};
use crate::engine::facade::tests::DA1_52;
use crate::engine::{Engine, EngineConfig};
use crate::storage::Size;
use proptest::prelude::*;

/// The fixed table hash seed of this file's engines.
const SEED: std::num::NonZeroU64 = std::num::NonZeroU64::MIN;

#[derive(Clone, Debug)]
enum Op {
    Read(u8),
    Da1,
    Answer(usize, u8),
    Cancel(usize),
    CancelAll,
    Ris,
    Consume(usize),
}

// `prop_oneof!` expands to proptest's boxed union, which the crate's disallowed-types lint names.
#[allow(
    clippy::disallowed_types,
    reason = "proptest's prop_oneof! builds a TupleUnion"
)]
fn op() -> impl Strategy<Value = Op> {
    prop_oneof![
        4 => (0u8..3).prop_map(Op::Read),
        3 => Just(Op::Da1),
        3 => (0usize..12, 0u8..3).prop_map(|(i, b)| Op::Answer(i, b)),
        2 => (0usize..12).prop_map(Op::Cancel),
        1 => Just(Op::CancelAll),
        1 => Just(Op::Ris),
        3 => (0usize..40).prop_map(Op::Consume),
    ]
}

const LETTER: [u8; 3] = [b'c', b's', b'p'];
const BODY: [(&[u8], &[u8]); 3] = [(b"", b""), (b"hi", b"aGk="), (b"a", b"YQ==")];

#[derive(Clone, Debug)]
enum Slot {
    Pending { id: u64, letter: u8 },
    Bytes(Vec<u8>),
}

/// What the reply stream must be: ordered slots, the resolved prefix readable.
#[derive(Default)]
struct Model {
    slots: Vec<Slot>,
    next_id: u64,
}

impl Model {
    fn pending(&self) -> Vec<(u64, u8)> {
        self.slots
            .iter()
            .filter_map(|s| match s {
                Slot::Pending { id, letter } => Some((*id, *letter)),
                Slot::Bytes(_) => None,
            })
            .collect()
    }

    fn empty(letter: u8) -> Vec<u8> {
        [b"\x1b]52;", &[letter][..], b";\x07"].concat()
    }

    fn read(&mut self, letter: u8) {
        if self.pending().len() >= 8 {
            self.slots.push(Slot::Bytes(Self::empty(letter)));
        } else {
            self.next_id += 1;
            self.slots.push(Slot::Pending {
                id: self.next_id,
                letter,
            });
        }
    }

    fn resolve(&mut self, id: u64, body: Option<usize>) {
        for s in &mut self.slots {
            if let Slot::Pending { id: p, letter } = s {
                if *p == id {
                    *s = Slot::Bytes(match body {
                        Some(b) if !BODY[b].0.is_empty() => {
                            [b"\x1b]52;", &[*letter][..], b";", BODY[b].1, b"\x07"].concat()
                        }
                        _ => Self::empty(*letter),
                    });
                    return;
                }
            }
        }
    }

    fn readable(&self) -> Vec<u8> {
        let mut out = Vec::new();
        for s in &self.slots {
            match s {
                Slot::Bytes(b) => out.extend_from_slice(b),
                Slot::Pending { .. } => break,
            }
        }
        out
    }

    fn consume(&mut self, n: usize) {
        let mut left = n.min(self.readable().len());
        while left > 0 {
            match self.slots.first_mut() {
                Some(Slot::Bytes(b)) if b.len() <= left => {
                    left -= b.len();
                    self.slots.remove(0);
                }
                Some(Slot::Bytes(b)) => {
                    b.drain(..left);
                    left = 0;
                }
                _ => break,
            }
        }
    }
}

proptest! {
    #[test]
    fn replies_follow_the_model(ops in prop::collection::vec(op(), 1..60)) {
        // Catches: any reorder, loss or double resolution of a reply slot (RIS, cancel, answer, consume).
        let mut cfg = EngineConfig::new(Size { rows: 4, cols: 10 }, SEED);
        cfg.clipboard = ClipboardPolicy { write: true, read: ReadPolicy::Ask };
        let mut e = Engine::with_config(cfg).expect("engine");
        let mut fx = Effects::new(DrainBudget::DEFAULT);
        let mut m = Model::default();
        for op in ops {
            match op {
                Op::Read(l) => {
                    let letter = LETTER[usize::from(l)];
                    e.feed(format!("\x1b]52;{};?\x07", char::from(letter)).as_bytes(), &mut fx);
                    m.read(letter);
                }
                Op::Da1 => {
                    e.feed(b"\x1b[c", &mut fx);
                    m.slots.push(Slot::Bytes(DA1_52.to_vec()));
                }
                Op::Answer(i, b) => {
                    let ids: Vec<RequestId> = e.outstanding().collect();
                    if let Some(id) = ids.get(i % ids.len().max(1)).copied() {
                        let body = ClipboardContents::new(BODY[usize::from(b)].0.to_vec());
                        prop_assert!(e.answer(id, Answer::Clipboard(Some(body)), &mut fx));
                        m.resolve(id.0, Some(usize::from(b)));
                    }
                }
                Op::Cancel(i) => {
                    let ids: Vec<RequestId> = e.outstanding().collect();
                    if let Some(id) = ids.get(i % ids.len().max(1)).copied() {
                        prop_assert!(e.cancel(id, &mut fx));
                        m.resolve(id.0, None);
                    }
                }
                Op::CancelAll => {
                    e.cancel_all(&mut fx);
                    for (id, _) in m.pending() {
                        m.resolve(id, None);
                    }
                }
                Op::Ris => {
                    e.feed(b"\x1bc", &mut fx);
                    for (id, _) in m.pending() {
                        m.resolve(id, None);
                    }
                }
                Op::Consume(n) => {
                    let got: Vec<u8> = e.replies().flatten().copied().collect();
                    let n = n.min(got.len());
                    e.consume_replies(n);
                    m.consume(n);
                }
            }
            fx.clear();
            let got: Vec<u8> = e.replies().flatten().copied().collect();
            prop_assert_eq!(got, m.readable());
            let ids: Vec<u64> = e.outstanding().map(|i| i.0).collect();
            prop_assert_eq!(ids, m.pending().into_iter().map(|p| p.0).collect::<Vec<_>>());
        }
    }
}
