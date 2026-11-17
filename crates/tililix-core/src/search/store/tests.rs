use super::*;

use crate::search::testing::{IdentityCodec, Rng, TestCodec};

/// Lines `ids`, each `width` bytes of text plus the line end.
fn text(ids: Range<u64>, width: usize) -> Vec<u8> {
    let mut out = Vec::new();
    for id in ids {
        let label = format!("{id:08}");
        out.extend_from_slice(label.as_bytes());
        out.resize(out.len() + width.saturating_sub(label.len()), b'x');
        out.push(b'\n');
    }
    out
}

fn read(store: &mut Store, range: Range<u64>, codec: &mut TestCodec) -> Vec<u8> {
    let mut out = Vec::new();
    store.read_lines(range, codec, &mut out).expect("readable");
    out
}

/// A store holding lines `0..n` of 99 bytes plus the line end (100 each).
fn filled(n: u64, codec: &mut TestCodec) -> Store {
    let mut store = Store::new(usize::MAX);
    store
        .append_lines(0, &text(0..n, 99), codec)
        .expect("contiguous");
    store.check();
    store
}

#[test]
fn store_append_then_read_back_equals_input() {
    let mut codec = TestCodec::default();
    let input = text(0..3000, 39);
    let mut store = Store::new(usize::MAX);
    store.append_lines(0, &input, &mut codec).expect("append");
    store.check();
    assert_eq!(store.coverage().newest, 0..3000);
    assert!(store.chunk_count() >= 1);
    assert_eq!(read(&mut store, 0..3000, &mut codec), input);
    assert_eq!(
        read(&mut store, 1200..1210, &mut codec),
        text(1200..1210, 39)
    );
}

#[test]
fn store_seals_at_first_newline_past_target() {
    let mut codec = TestCodec::default();
    let store = filled(2000, &mut codec);
    // 656 lines of 100 bytes is 65_600, the first line end past 65_536.
    assert_eq!(store.chunk(0).plain_len(), 65_600);
    assert_eq!(store.chunk(0).lines(), 656);
    assert!(store.chunk(0).is_packed());
    assert_eq!(store.chunk(1).first_line(), 656);
}

#[test]
fn store_cuts_a_single_huge_line_with_skip_and_continues() {
    let mut codec = TestCodec::default();
    let mut input = vec![b'a'; 1_300_000];
    input.push(b'\n');
    let mut store = Store::new(usize::MAX);
    store.append_lines(0, &input, &mut codec).expect("append");
    store.check();
    assert_eq!(store.chunk_count(), 3);
    assert_eq!(store.chunk(0).plain_len() as usize, CHUNK_CUT);
    assert!(store.chunk(0).continues());
    assert_eq!(store.chunk(0).skip(), 0);
    assert_eq!(store.chunk(1).skip() as usize, CHUNK_CUT);
    assert!(store.chunk(1).continues());
    assert_eq!(store.chunk(2).skip() as usize, 2 * CHUNK_CUT);
    assert!(!store.chunk(2).continues());
    assert_eq!(store.chunk(2).first_line(), 0);
    assert_eq!(store.coverage().newest, 0..1);
    assert_eq!(read(&mut store, 0..1, &mut codec), input);
}

#[test]
fn store_keeps_a_head_only_after_a_continued_chunk() {
    let mut codec = TestCodec::default();
    let mut input = vec![b'a'; 1_300_000];
    input.push(b'\n');
    input.extend(text(1..2000, 99));
    let mut store = Store::new(usize::MAX);
    store.append_lines(0, &input, &mut codec).expect("append");
    assert!(store.chunk(0).head().is_none());
    assert_eq!(store.chunk(1).head().map(<[u8]>::len), Some(SEAM_HEAD));
    assert_eq!(store.chunk(2).head().map(<[u8]>::len), Some(SEAM_HEAD));
    assert!(store.chunk(3).head().is_none());
}

#[test]
fn store_drop_below_removes_whole_chunks_only() {
    let mut codec = TestCodec::default();
    let mut store = filled(3000, &mut codec);
    let third = store.chunk(2).first_line();
    store.drop_below(third + 5);
    store.check();
    assert_eq!(store.chunk(0).first_line(), third);
    assert_eq!(store.coverage().newest.start, third);
    assert_eq!(
        read(&mut store, third..3000, &mut codec),
        text(third..3000, 99)
    );
    let first = store.chunk(0).first_line();
    store.drop_below(first);
    assert_eq!(store.chunk(0).first_line(), first, "nothing entirely below");
}

#[test]
fn store_cut_end_inside_a_sealed_chunk_keeps_it_plain() {
    let mut codec = TestCodec::default();
    let mut store = filled(2000, &mut codec);
    let sealed = store.chunk_count();
    store.cut_end(700, &mut codec);
    store.check();
    assert_eq!(store.coverage().newest, 0..700);
    assert!(sealed > 2);
    assert_eq!(
        store.chunk_count(),
        1,
        "later chunks and the cut one leave the list"
    );
    assert_eq!(
        store.open_bytes(),
        44 * 100,
        "the cut chunk is plain and open again"
    );
    assert_eq!(read(&mut store, 0..700, &mut codec), text(0..700, 99));
    store
        .append_lines(700, &text(700..900, 99), &mut codec)
        .expect("appends continue");
    assert_eq!(read(&mut store, 0..900, &mut codec), text(0..900, 99));
}

#[test]
fn store_splice_replaces_lines_and_moves_nothing() {
    let mut codec = TestCodec::default();
    let mut store = filled(2000, &mut codec);
    let later = store.chunk(1).first_line();
    let replacement = text(5000..5003, 20);
    store
        .splice(100..103, &replacement, &mut codec)
        .expect("splice");
    store.check();
    assert_eq!(store.coverage().newest, 0..2000);
    assert_eq!(store.chunk(1).first_line(), later, "no id moves");
    let mut expect = text(0..100, 99);
    expect.extend(&replacement);
    expect.extend(text(103..2000, 99));
    assert_eq!(read(&mut store, 0..2000, &mut codec), expect);
    assert_eq!(
        store.splice(100..103, &text(0..4, 99), &mut codec),
        Err(Rejected::NotContiguous),
        "a different number of lines is refused"
    );
}

#[test]
fn store_gap_open_prepend_close_gives_one_run() {
    let mut codec = TestCodec::default();
    let mut store = filled(1000, &mut codec);
    store.open_gap(5000);
    assert_eq!(store.gap(), Some(1000..5000));
    store
        .append_lines(5000, &text(5000..5200, 99), &mut codec)
        .expect("append");
    assert!(!store.close_gap(), "the gap is still open");
    for start in (0..8u64).rev().map(|k| 1000 + k * 500) {
        store
            .prepend_lines(start + 500, &text(start..start + 500, 99), &mut codec)
            .expect("prepend");
        store.check();
    }
    assert!(store.close_gap());
    assert_eq!(store.gap(), None);
    assert_eq!(store.coverage().newest, 0..5200);
    assert_eq!(read(&mut store, 0..5200, &mut codec), text(0..5200, 99));
}

#[test]
fn store_splice_in_the_older_part_leaves_the_gap_and_the_newest_part_alone() {
    let mut codec = TestCodec::default();
    let mut store = filled(3000, &mut codec);
    store.open_gap(9000);
    store
        .append_lines(9000, &text(9000..9300, 99), &mut codec)
        .expect("append");
    let (older_chunks, newest_chunks) = (store.chunk_count(), 1);
    assert!(older_chunks > 3);
    // Wider lines: the rebuilt chunks outnumber the ones they replace.
    store
        .splice(100..2000, &text(100..2000, 399), &mut codec)
        .expect("splice");
    store.check();
    assert!(store.chunk_count() > older_chunks + newest_chunks - 1);
    assert_eq!(store.gap(), Some(3000..9000));
    assert_eq!(store.coverage().older, 0..3000);
    assert_eq!(store.coverage().newest, 9000..9300);
    assert_eq!(
        store.splice(100..2000, &text(100..2000, 9), &mut codec),
        Ok(())
    );
    for start in (0..12u64).rev().map(|k| 3000 + k * 500) {
        store
            .prepend_lines(start + 500, &text(start..start + 500, 99), &mut codec)
            .expect("prepend");
        store.check();
    }
    assert!(store.close_gap());
    let mut want = text(0..100, 99);
    want.extend(text(100..2000, 9));
    want.extend(text(2000..9300, 99));
    assert!(read(&mut store, 0..9300, &mut codec) == want);
}

#[test]
fn store_second_flood_drops_the_partial_newest_part() {
    let mut codec = TestCodec::default();
    let mut store = filled(1000, &mut codec);
    store.open_gap(5000);
    store
        .append_lines(5000, &text(5000..5100, 99), &mut codec)
        .expect("append");
    store.open_gap(9000);
    store.check();
    assert_eq!(store.gap(), Some(1000..9000));
    assert_eq!(store.coverage().older, 0..1000);
    assert_eq!(store.coverage().newest, 9000..9000);
    let mut out = Vec::new();
    assert_eq!(
        store.read_lines(5000..5100, &mut codec, &mut out),
        Err(ReadError::Uncovered)
    );
    assert_eq!(read(&mut store, 0..1000, &mut codec), text(0..1000, 99));
}

#[test]
fn store_gap_start_pruned_shrinks_gap() {
    let mut codec = TestCodec::default();
    let mut store = filled(1000, &mut codec);
    store.open_gap(5000);
    store
        .append_lines(5000, &text(5000..5100, 99), &mut codec)
        .expect("append");
    store.drop_below(3000);
    store.check();
    assert_eq!(store.gap(), Some(3000..5000));
    assert!(store.coverage().older.is_empty());
}

#[test]
fn store_older_part_pruned_entirely_is_dropped() {
    let mut codec = TestCodec::default();
    let mut store = filled(1000, &mut codec);
    store.open_gap(5000);
    store
        .append_lines(5000, &text(5000..7000, 99), &mut codec)
        .expect("append");
    let before = store.bytes();
    store.drop_below(5000 + 700);
    store.check();
    assert_eq!(store.gap(), None);
    assert!(store.coverage().older.is_empty());
    assert!(store.bytes() < before);
    let start = store.coverage().newest.start;
    assert!((5000..=5700).contains(&start));
    assert_eq!(
        read(&mut store, start..7000, &mut codec),
        text(start..7000, 99)
    );
}

#[test]
fn store_ceiling_counts_chunks_metadata_plain_and_matches() {
    let mut codec = IdentityCodec;
    let mut store = Store::new(usize::MAX);
    store
        .append_lines(0, &text(0..2000, 99), &mut codec)
        .expect("append");
    let chunks: usize = (0..store.chunk_count())
        .map(|i| store.chunk(i).plain_len() as usize + CHUNK_META_BYTES)
        .sum();
    assert!(store.open_bytes() > 0);
    assert_eq!(store.bytes(), chunks + store.open_bytes());
    let before = store.bytes();
    store.charge_matches(24_000);
    assert_eq!(store.bytes(), before + 24_000);
    store.charge_matches(0);
    assert_eq!(store.bytes(), before);
}

#[test]
fn store_past_ceiling_raises_floor_and_refuses_older_reads() {
    let mut codec = IdentityCodec;
    let mut store = Store::new(272_800);
    store
        .append_lines(0, &text(0..13_000, 99), &mut codec)
        .expect("append");
    store.check();
    assert!(store.bytes() <= 272_800);
    assert!(store.floor() > 0);
    assert_eq!(store.coverage().newest.start, store.chunk(0).first_line());
    assert!(store.over_ceiling());
    let floor = store.floor();
    assert_eq!(
        store.prepend_lines(floor, &text(floor - 10..floor, 99), &mut codec),
        Err(Rejected::BelowFloor)
    );
}

#[test]
fn store_adversarial_two_byte_lines_cost_two_bytes_each() {
    let mut codec = IdentityCodec;
    let mut store = Store::new(usize::MAX);
    store
        .append_lines(0, &b"x\n".repeat(100_000), &mut codec)
        .expect("append");
    assert_eq!(store.coverage().newest, 0..100_000);
    let chunks = store.chunk_count() + 1;
    assert!(store.bytes() <= 200_000 + chunks * CHUNK_META_BYTES);
}

#[test]
fn store_codec_corrupt_marks_the_chunk_for_one_reread_then_given_up() {
    let mut codec = TestCodec::default();
    let mut store = filled(2000, &mut codec);
    let lines = store.chunk(0).first_line()..store.chunk(0).first_line() + 656;
    codec.corrupt = true;
    let mut out = Vec::new();
    assert_eq!(
        store.decode_chunk(0, &mut codec, &mut out),
        Err(DecodeError::Reread)
    );
    assert_eq!(store.pending_reread(), Some(lines.clone()));
    codec.corrupt = false;
    store
        .splice(lines.clone(), &text(lines.clone(), 99), &mut codec)
        .expect("reread");
    store.check();
    assert_eq!(store.pending_reread(), None);
    assert_eq!(
        read(&mut store, lines.clone(), &mut codec),
        text(lines.clone(), 99)
    );
    codec.corrupt = true;
    assert_eq!(
        store.decode_chunk(0, &mut codec, &mut out),
        Err(DecodeError::GivenUp)
    );
    assert_eq!(store.given_up_lines(), 656);
    assert_eq!(
        store.decode_chunk(0, &mut codec, &mut out),
        Err(DecodeError::GivenUp)
    );
    assert_eq!(
        store.read_lines(lines, &mut codec, &mut out),
        Err(ReadError::GivenUp)
    );
}

#[test]
fn store_codec_alloc_failure_keeps_chunk_plain_and_retries_next_seal() {
    let mut codec = TestCodec {
        fail_compress: 1,
        ..TestCodec::default()
    };
    let mut store = Store::new(usize::MAX);
    store
        .append_lines(0, &text(0..700, 99), &mut codec)
        .expect("append");
    assert_eq!(store.chunk_count(), 1);
    assert!(!store.chunk(0).is_packed(), "kept plain");
    assert_eq!(read(&mut store, 0..700, &mut codec), text(0..700, 99));
    store
        .append_lines(700, &text(700..1400, 99), &mut codec)
        .expect("append");
    store.check();
    assert!(store.chunk(0).is_packed(), "retried at the next seal");
    assert!(store.chunk(1).is_packed());
}

impl Rng {
    fn line(&mut self, huge: bool) -> Vec<u8> {
        let len = if huge {
            CHUNK_CUT as u64 + 1 + self.below(20_000)
        } else {
            self.below(300)
        };
        let letter = b'a' + self.below(26) as u8;
        let mut line = vec![letter; len as usize];
        line.push(b'\n');
        line
    }
}

#[test]
fn store_random_appends_drops_cuts_and_splices_read_back_like_a_model() {
    let mut codec = TestCodec::default();
    for seed in 1..=12u64 {
        let mut rng = Rng::new(seed);
        let mut store = Store::new(usize::MAX);
        let mut model: Vec<Vec<u8>> = Vec::new();
        for step in 0..30 {
            let op = rng.below(5);
            match op {
                0 | 1 => {
                    let first = model.len() as u64;
                    let mut chunk = Vec::new();
                    for _ in 0..rng.below(400) + 1 {
                        let huge = rng.below(400) == 0;
                        let line = rng.line(huge);
                        chunk.extend_from_slice(&line);
                        model.push(line);
                    }
                    store
                        .append_lines(first, &chunk, &mut codec)
                        .expect("append");
                }
                2 => {
                    let end = store.coverage().newest.end;
                    let start = store.coverage().newest.start;
                    let new_end = start + rng.below(end - start + 1);
                    store.cut_end(new_end, &mut codec);
                    model.truncate(new_end as usize);
                }
                3 if !store.coverage().newest.is_empty() => {
                    let cov = store.coverage().newest;
                    let a = cov.start + rng.below(cov.end - cov.start);
                    let b = (a + 1 + rng.below(4)).min(cov.end);
                    let mut new = Vec::new();
                    for _ in a..b {
                        let huge = rng.below(20) == 0;
                        new.push(rng.line(huge));
                    }
                    let new_text: Vec<u8> = new.concat();
                    store.splice(a..b, &new_text, &mut codec).expect("splice");
                    model.splice(a as usize..b as usize, new);
                }
                _ => {
                    let cov = store.coverage().newest;
                    if cov.end > cov.start {
                        store.drop_below(cov.start + rng.below(cov.end - cov.start));
                    }
                }
            }
            store.check();
            let mut cov = store.coverage().newest;
            assert_eq!(
                cov.end,
                model.len() as u64,
                "seed {seed} step {step} op {op}"
            );
            if store.starts_mid_line() {
                // Pruning left the tail of a cut line: its first line is partial.
                cov.start += 1;
            }
            let expect: Vec<u8> = model[cov.start as usize..cov.end as usize].concat();
            let got = read(&mut store, cov.clone(), &mut codec);
            assert!(
                got == expect,
                "seed {seed} step {step} op {op}: {} vs {} bytes",
                got.len(),
                expect.len()
            );
        }
    }
}

#[test]
fn store_append_piece_continues_a_line_across_calls_and_cuts() {
    let mut codec = TestCodec::default();
    let mut store = Store::new(usize::MAX);
    let long: Vec<u8> = (0..(CHUNK_CUT * 2 + 12_345))
        .map(|i| b'a' + (i % 23) as u8)
        .collect();
    let mut want = b"first\n".to_vec();
    want.extend_from_slice(&long);
    want.extend_from_slice(b"\nlast\n");
    let start = 5_000;
    // Pieces of 100 000 bytes, the first one carrying the short line.
    let mut at = 0;
    while at < want.len() {
        let end = (at + 100_000).min(want.len());
        let first = if at == 0 {
            start
        } else {
            store.coverage().newest.end
        };
        store
            .append_piece(first, &want[at..end], &mut codec)
            .expect("piece");
        store.check();
        at = end;
    }
    assert_eq!(store.coverage().newest, start..start + 3);
    assert!(store.chunk_count() >= 3, "a cut line makes chunks");
    let got = read(&mut store, start..start + 3, &mut codec);
    assert_eq!(got, want, "the pieces read back as one text");
    let cut = store.chunk(1);
    assert!(cut.skip() > 0 && store.chunk(0).continues());
}
