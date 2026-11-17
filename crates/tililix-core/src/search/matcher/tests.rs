use std::ops::Range;

use super::*;
use crate::search::store::{Codec, CHUNK_CUT};
use crate::search::testing::{IdentityCodec, TestCodec};

fn key(line: LineId, byte: u32) -> Key {
    Key { line, byte }
}

fn scanner(needle: &str) -> Scanner {
    Scanner::new(needle.as_bytes()).expect("valid needle")
}

/// Every overlapping match by brute force.
fn naive(text: &[u8], first_line: LineId, needle: &[u8]) -> Vec<Key> {
    let mut out = Vec::new();
    let (mut line, mut start) = (first_line, 0);
    for p in 0..text.len() {
        if text[p..].starts_with(needle) {
            out.push(key(line, (p - start) as u32));
        }
        if text[p] == b'\n' {
            line += 1;
            start = p + 1;
        }
    }
    out
}

fn lines_text(ids: Range<u64>) -> Vec<u8> {
    ids.flat_map(|i| format!("{i:08}-ab x\n").into_bytes())
        .collect()
}

/// Runs the cursor to the end; keys ascending, whether capped, lines scanned.
fn scan_store(
    store: &mut Store,
    s: &Scanner,
    cap: usize,
    step_bytes: usize,
    codec: &mut dyn Codec,
) -> (Vec<Key>, bool, u64) {
    let mut cursor = ScanCursor::new();
    let mut budget = ScanBudget::new(cap);
    let (mut all, mut lines, mut scratch) = (Vec::new(), 0, Vec::new());
    loop {
        let mut out = Vec::new();
        let r = scan_step(
            s,
            store,
            codec,
            &mut cursor,
            &mut budget,
            step_bytes,
            &mut || true,
            &mut scratch,
            &mut out,
        );
        all.splice(0..0, out);
        lines += r.lines;
        match r.step {
            Step::More => {}
            Step::Done => return (all, budget.capped(), lines),
            other => panic!("unexpected {other:?}"),
        }
    }
}

fn base(first_line: LineId) -> ChunkBase {
    ChunkBase {
        first_line,
        skip: 0,
        continues: false,
    }
}

#[test]
fn scan_equals_a_naive_overlapping_search() {
    let mut state = 0x2545_F491_4F6C_DD1Du64;
    for needle in ["a", "ab", "aab", "aaaa"] {
        let text: Vec<u8> = (0..6000)
            .map(|_| {
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                b"aab\n"[(state % 4) as usize]
            })
            .collect();
        let s = scanner(needle);
        let mut out = Vec::new();
        scan_chunk(
            &s,
            &text,
            base(7),
            None,
            &mut ScanBudget::new(usize::MAX),
            &mut out,
        );
        assert_eq!(out, naive(&text, 7, needle.as_bytes()), "needle {needle}");
    }
}

#[test]
fn scan_gives_line_ids_and_byte_in_line() {
    let s = scanner("ab");
    let mut out = Vec::new();
    scan_chunk(
        &s,
        b"ab\nxab\nzzz\nab\n",
        base(10),
        None,
        &mut ScanBudget::new(99),
        &mut out,
    );
    assert_eq!(out, vec![key(10, 0), key(11, 1), key(13, 0)]);
    // A chunk that starts inside a line counts the bytes before it.
    let mut out = Vec::new();
    let mid = ChunkBase {
        first_line: 4,
        skip: 5,
        continues: false,
    };
    scan_chunk(
        &s,
        b"ab\nab\n",
        mid,
        None,
        &mut ScanBudget::new(99),
        &mut out,
    );
    assert_eq!(out, vec![key(4, 5), key(5, 0)]);
}

#[test]
fn scan_newest_first_stops_at_exactly_the_newest_10000() {
    let mut store = Store::new(usize::MAX);
    store
        .append_lines(0, &b"ab\n".repeat(25_000), &mut IdentityCodec)
        .expect("append");
    assert!(store.chunk_count() >= 1);
    let s = scanner("a");
    let (keys, capped, _) = scan_store(&mut store, &s, 10_000, 1, &mut IdentityCodec);
    assert!(capped);
    assert_eq!(keys.len(), 10_000);
    assert_eq!(keys.first(), Some(&key(15_000, 0)));
    assert_eq!(keys.last(), Some(&key(24_999, 0)));

    let (all, capped, _) = scan_store(&mut store, &s, 25_000, 1, &mut IdentityCodec);
    assert!(!capped, "exactly the cap, nothing older: no \"+\"");
    assert_eq!(all.len(), 25_000);
}

fn needle_over_a_cut(needle: &str, seal_the_next: bool) {
    let mut text = vec![b'x'; CHUNK_CUT - 500];
    text.extend_from_slice(needle.as_bytes());
    text.extend(std::iter::repeat_n(b'x', 200));
    text.push(b'\n');
    if seal_the_next {
        text.extend(lines_text(0..8000));
    } else {
        text.extend_from_slice(b"tail\n");
    }
    let mut store = Store::new(usize::MAX);
    let mut codec = TestCodec::default();
    store.append_lines(0, &text, &mut codec).expect("append");
    let s = scanner(needle);
    let (keys, _, _) = scan_store(&mut store, &s, 10_000, 1 << 20, &mut codec);
    assert_eq!(
        keys,
        vec![key(0, (CHUNK_CUT - 500) as u32)],
        "seal {seal_the_next}"
    );
}

#[test]
fn scan_needle_of_256_four_byte_chars_over_a_cut_line() {
    let needle = "\u{1F600}".repeat(256);
    assert_eq!(needle.len(), crate::search::MAX_NEEDLE_BYTES);
    needle_over_a_cut(&needle, false);
    needle_over_a_cut(&needle, true);
}

#[test]
fn scan_seam_match_counted_once() {
    let mut text = vec![b'x'; CHUNK_CUT - 2];
    text.extend_from_slice(b"abcd");
    text.extend(std::iter::repeat_n(b'x', 10));
    text.extend_from_slice(b"abcd\n");
    let mut store = Store::new(usize::MAX);
    store
        .append_lines(0, &text, &mut TestCodec::default())
        .expect("append");
    let s = scanner("abcd");
    let (keys, _, _) = scan_store(&mut store, &s, 10_000, 1 << 20, &mut TestCodec::default());
    assert_eq!(
        keys,
        vec![
            key(0, (CHUNK_CUT - 2) as u32),
            key(0, (CHUNK_CUT + 12) as u32)
        ]
    );
}

#[test]
fn scan_resumes_across_steps_and_stops_on_generation_change() {
    let text = lines_text(0..20_000);
    let mut store = Store::new(usize::MAX);
    store
        .append_lines(0, &text, &mut TestCodec::default())
        .expect("append");
    assert!(store.chunk_count() > 3);
    let s = scanner("ab");
    let expect = naive(&text, 0, b"ab");

    let (keys, _, lines) = scan_store(&mut store, &s, usize::MAX, 1, &mut TestCodec::default());
    assert_eq!(keys, expect);
    assert_eq!(lines, 20_000, "every line is reported scanned once");

    let (mut cursor, mut budget, mut scratch) =
        (ScanCursor::new(), ScanBudget::new(usize::MAX), Vec::new());
    let mut out = Vec::new();
    let stopped = scan_step(
        &s,
        &mut store,
        &mut TestCodec::default(),
        &mut cursor,
        &mut budget,
        1,
        &mut || false,
        &mut scratch,
        &mut out,
    );
    assert_eq!((stopped.step, stopped.lines), (Step::Stopped, 0));
    assert!(out.is_empty());
    let mut all = Vec::new();
    loop {
        let mut out = Vec::new();
        let r = scan_step(
            &s,
            &mut store,
            &mut TestCodec::default(),
            &mut cursor,
            &mut budget,
            1,
            &mut || true,
            &mut scratch,
            &mut out,
        );
        all.splice(0..0, out);
        if r.step == Step::Done {
            break;
        }
    }
    assert_eq!(all, expect, "a stopped scan resumes where it was");
}

#[test]
fn scan_aa_over_512k_of_a_is_capped_per_chunk() {
    let mut text = vec![b'a'; CHUNK_CUT - 1];
    text.push(b'\n');
    let mut store = Store::new(usize::MAX);
    store
        .append_lines(0, &text, &mut IdentityCodec)
        .expect("append");
    assert_eq!(store.chunk_count(), 1);
    let s = scanner("aa");
    let (keys, capped, lines) = scan_store(&mut store, &s, 10_000, 1 << 20, &mut IdentityCodec);
    assert!(capped);
    assert_eq!(lines, 1, "the chunk's lines are still reported");
    assert_eq!(keys.len(), 10_000);
    let last = (CHUNK_CUT - 3) as u32;
    assert_eq!(keys.first(), Some(&key(0, last - 9_999)));
    assert_eq!(keys.last(), Some(&key(0, last)));
}

#[test]
fn scan_incremental_update_equals_full_rescan() {
    for codec in [
        &mut IdentityCodec as &mut dyn Codec,
        &mut TestCodec::default(),
    ] {
        let s = scanner("7");
        let mut store = Store::new(usize::MAX);
        store
            .append_lines(0, &lines_text(0..3000), codec)
            .expect("append");
        let (before, _, _) = scan_store(&mut store, &s, usize::MAX, 1 << 20, codec);
        let added = lines_text(3000..4500);
        store.append_lines(3000, &added, codec).expect("append");
        let (full, _, _) = scan_store(&mut store, &s, usize::MAX, 1 << 20, codec);
        let mut incremental = before;
        scan_chunk(
            &s,
            &added,
            base(3000),
            None,
            &mut ScanBudget::new(usize::MAX),
            &mut incremental,
        );
        assert!(!full.is_empty());
        assert_eq!(incremental, full);
    }
}

#[test]
fn scan_tail_matches_use_tail_line_ids() {
    let mut store = Store::new(usize::MAX);
    store.set_tail(5000, b"foo\nbar foo\nfoo foo\n");
    let mut out = Vec::new();
    scan_tail(&scanner("foo"), store.tail(), &mut out);
    assert_eq!(
        out,
        vec![key(5000, 0), key(5001, 4), key(5002, 0), key(5002, 4)]
    );
}

#[test]
fn the_cursor_reports_how_far_the_scan_got() {
    let mut store = Store::new(usize::MAX);
    let text = lines_text(0..20_000);
    store
        .append_lines(0, &text, &mut TestCodec::default())
        .expect("append");
    let s = scanner("ab");
    let (mut cursor, mut budget, mut scratch) =
        (ScanCursor::new(), ScanBudget::new(usize::MAX), Vec::new());
    assert!(!cursor.started() && !cursor.is_done() && cursor.reached().is_none());
    let mut out = Vec::new();
    let r = scan_step(
        &s,
        &mut store,
        &mut TestCodec::default(),
        &mut cursor,
        &mut budget,
        1,
        &mut || true,
        &mut scratch,
        &mut out,
    );
    assert_eq!(r.step, Step::More);
    assert!(cursor.started() && !cursor.is_done());
    let (line, _) = cursor.reached().expect("a chunk was scanned");
    assert!(line > 0 && line < 20_000, "reached line {line}");
    let first = out.first().expect("a match").line;
    assert!(first >= line, "matches start at the reached line");
    loop {
        let mut out = Vec::new();
        let r = scan_step(
            &s,
            &mut store,
            &mut TestCodec::default(),
            &mut cursor,
            &mut budget,
            1 << 20,
            &mut || true,
            &mut scratch,
            &mut out,
        );
        if r.step == Step::Done {
            break;
        }
    }
    assert!(cursor.is_done());
    assert_eq!(cursor.reached().map(|(l, _)| l), Some(0));
}

#[test]
fn a_line_stored_in_pieces_is_found_across_piece_and_cut_seams() {
    let mut store = Store::new(usize::MAX);
    let mut text: Vec<u8> = (0..CHUNK_CUT * 2 + 7_000)
        .map(|i| b'a' + (i % 5) as u8)
        .collect();
    // Needles at the 100 000-byte piece boundary, the cut, and near the end.
    for at in [99_996, CHUNK_CUT - 3, CHUNK_CUT * 2 + 6_000] {
        text[at..at + 8].copy_from_slice(b"zqxjzqxj");
    }
    text.push(b'\n');
    let mut at = 0;
    while at < text.len() {
        let end = (at + 100_000).min(text.len());
        store
            .append_piece(10, &text[at..end], &mut TestCodec::default())
            .expect("piece");
        at = end;
    }
    let s = scanner("zqxjzqxj");
    let (keys, _, _) = scan_store(&mut store, &s, usize::MAX, 1, &mut TestCodec::default());
    assert_eq!(keys, naive(&text, 10, b"zqxjzqxj"));
    assert_eq!(keys.len(), 3);
}
