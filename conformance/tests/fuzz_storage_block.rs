//! Fuzz target for the frozen block decoder: any bytes, any resident table: no panic, no
//! over-read, and an `Ok` result is structurally valid.

use std::sync::atomic::{AtomicU64, Ordering};

use tililix_engine::storage::block::{Block, BlockWriter, LineFlags};
use tililix_engine::storage::{Color, Lz4Safe, Semantic, Style};

/// Reads fixed-width fields off the fuzz bytes, zero past the end.
struct Take<'a>(&'a [u8]);

impl<'a> Take<'a> {
    fn byte(&mut self) -> u8 {
        let (first, rest) = self.0.split_first().map_or((0, &[][..]), |(f, r)| (*f, r));
        self.0 = rest;
        first
    }

    fn rest(self) -> &'a [u8] {
        self.0
    }
}

/// Decodes `block` and, when it is accepted, checks it is structurally valid against `cells`.
fn check_decode(block: &Block, cells: &[u32]) -> bool {
    let Ok(d) = block.decode(&Lz4Safe) else {
        return false;
    };
    assert_eq!(d.line_count(), cells.len());
    for (i, &c) in cells.iter().enumerate() {
        let l = d.line(i).expect("every declared line exists");
        assert_eq!(l.cells, c);
        let mut last = None;
        for r in l.runs {
            assert!(r.start < l.cells);
            assert!(last.is_none_or(|p| r.start > p));
            last = Some(r.start);
        }
        let _ = l.styled_runs();
    }
    true
}

#[test]
fn decode_is_total_for_arbitrary_payloads_and_resident_tables() {
    bolero::check!().with_type::<Vec<u8>>().for_each(|data| {
        let mut take = Take(data);
        let lines = usize::from(take.byte() % 9);
        let cells: Vec<u32> = (0..lines).map(|_| u32::from(take.byte())).collect();
        let text_bytes = u64::from(take.byte()) * 3;
        let payload = take.rest().to_vec();
        let block = Block::from_raw_parts(
            payload,
            cells.clone(),
            vec![LineFlags::empty(); lines],
            text_bytes,
        );
        check_decode(&block, &cells);
    });
}

/// A valid block built from the fuzz bytes: up to four lines of printable text, each with up to
/// three style runs drawn from three styles. Returns the block and the bytes that are left.
fn valid_block(take: &mut Take<'_>) -> Block {
    let mut w = BlockWriter::new();
    let styles = [
        Style::default(),
        Style {
            fg: Color::Palette(3),
            ..Style::default()
        },
        Style {
            bg: Color::Rgb(1, 2, 3),
            ..Style::default()
        },
    ];
    let link = w.intern_link(Some("id"), "https://example.org/");
    let idx: Vec<u32> = styles
        .iter()
        .enumerate()
        .map(|(i, st)| {
            let link = if i == 2 { link } else { 0 };
            w.intern_style(*st, link, Semantic::None)
        })
        .collect();
    for _ in 0..=(take.byte() % 4) {
        let n = usize::from(take.byte() % 12);
        let text: Vec<u8> = (0..n).map(|_| b' ' + take.byte() % 95).collect();
        w.text_mut().extend_from_slice(&text);
        let (mut at, mut runs) = (0_u32, 0_u32);
        for _ in 0..(take.byte() % 4) {
            let step = 1 + u32::from(take.byte() % 4);
            let start = if runs == 0 { step - 1 } else { step };
            if at + start >= n as u32 {
                break;
            }
            at += start;
            w.push_run_raw(start, idx[usize::from(take.byte()) % idx.len()]);
            runs += 1;
        }
        w.close_line(n as u32, LineFlags::empty(), runs);
    }
    Block::from_writer(w)
}

/// Structure-aware: start from a valid payload, then flip, overwrite, insert and delete bytes
/// (the counts and offsets sit at the front, so the first bytes are hit often), and also lie
/// about the resident table. Most inputs pass the version byte.
#[test]
fn decode_is_total_for_mutated_valid_blocks() {
    static ACCEPTED: AtomicU64 = AtomicU64::new(0);
    static SEEN: AtomicU64 = AtomicU64::new(0);
    bolero::check!().with_type::<Vec<u8>>().for_each(|data| {
        let mut take = Take(data);
        let block = valid_block(&mut take);
        let (payload, cells) = block.debug_payload();
        let (mut payload, mut cells) = (payload.to_vec(), cells.to_vec());
        let mut text_bytes = block.text_bytes();
        let n_ops = take.byte() % 6;
        for _ in 0..n_ops {
            let kind = take.byte() % 7;
            let at = if take.byte() % 2 == 0 {
                usize::from(take.byte()) % payload.len().clamp(1, 24)
            } else {
                usize::from(take.byte()) % payload.len().max(1)
            };
            let v = take.byte();
            match kind {
                0 => {
                    if let Some(b) = payload.get_mut(at) {
                        *b ^= 1 << (v % 8);
                    }
                }
                1 => {
                    if let Some(b) = payload.get_mut(at) {
                        *b = v;
                    }
                }
                2 => payload.insert(at.min(payload.len()), v),
                3 => {
                    if at < payload.len() {
                        payload.remove(at);
                    }
                }
                4 => {
                    let slot = usize::from(v) % cells.len().max(1);
                    if let Some(c) = cells.get_mut(slot) {
                        *c = u32::from(take.byte());
                    }
                }
                5 => text_bytes = text_bytes.wrapping_add(u64::from(v)),
                _ => payload.truncate(at),
            }
        }
        let n = cells.len();
        let mutated = Block::from_raw_parts(
            payload,
            cells.clone(),
            vec![LineFlags::empty(); n],
            text_bytes,
        );
        SEEN.fetch_add(1, Ordering::Relaxed);
        if check_decode(&mutated, &cells) {
            ACCEPTED.fetch_add(1, Ordering::Relaxed);
        }
    });
    // Bolero may run only the corpus under some runners; when it ran, the unmutated and
    // lightly mutated inputs must have been accepted often enough to prove the generator
    // reaches past the version byte.
    let (seen, accepted) = (
        SEEN.load(Ordering::Relaxed),
        ACCEPTED.load(Ordering::Relaxed),
    );
    eprintln!("mutated blocks: {seen} seen, {accepted} accepted");
    assert!(
        seen == 0 || accepted > 0,
        "no mutated block was ever accepted ({seen} seen)"
    );
}

#[test]
fn valid_blocks_decode() {
    for seed in 0..=255_u8 {
        let bytes: Vec<u8> = (0..64_u8)
            .map(|i| seed.wrapping_mul(31).wrapping_add(i.wrapping_mul(7)))
            .collect();
        let block = valid_block(&mut Take(&bytes));
        let (_, cells) = block.debug_payload();
        let cells = cells.to_vec();
        assert!(check_decode(&block, &cells), "seed {seed}");
    }
}

#[test]
fn packed_blocks_are_total_for_arbitrary_bodies() {
    bolero::check!().with_type::<Vec<u8>>().for_each(|data| {
        let mut out = Vec::new();
        let len = data.first().map_or(0, |b| usize::from(*b) * 4_000);
        let _ = tililix_engine::storage::BlockCodec::decompress(
            &Lz4Safe,
            data.get(1..).unwrap_or(&[]),
            len,
            &mut out,
        );
        assert!(out.len() == len || out.is_empty());
    });
}
