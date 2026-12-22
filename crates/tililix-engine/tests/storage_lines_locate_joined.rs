//! `locate` takes offsets into the joined text of a line and the pieces that continue it.

mod search_support;

use search_support::ERig;
use tililix_engine::storage::{
    BlockCache, LineCell, LineId, LineResume, LineSource, LocateLimits, Pos, ReadError, ReadLimits,
    ScreenKey, DEFAULT_CACHE_BYTES,
};

const BIG: LocateLimits = LocateLimits {
    max_scan_bytes: 1 << 30,
};

/// A 2.5 MiB line of digits followed by short lines, so the long line is stored as pieces.
fn rig_with_long_line() -> ERig {
    let mut v = ERig::new(24, 80);
    v.feed(&"0123456789".repeat(260_000).into_bytes());
    v.feed(b"\r\n");
    v.push_lines(40);
    v.settle();
    v.scan_widths_at(7);
    v
}

/// Byte lengths of the first three pieces of the long line, and its first id.
fn piece_lengths<S: LineSource>(src: &S, cache: &mut BlockCache) -> (LineId, [usize; 3]) {
    let first = src.bounds().first_line;
    let mut lens = [0_usize; 3];
    for (i, len) in lens.iter_mut().enumerate() {
        let id = first.saturating_add(u64::try_from(i).expect("small"));
        // 2.6 MB: two full pieces that continue, then the last one
        assert_eq!(src.continues(id).expect("flag"), i < 2, "piece {i}");
        let mut text = String::new();
        let lim = ReadLimits {
            max_lines: 1,
            max_bytes: 4 << 20,
            max_blocks_decoded: 8,
        };
        src.read_lines(
            Pos { line: id, off: 0 },
            &lim,
            LineResume::default(),
            cache,
            &mut text,
        )
        .expect("piece");
        *len = text.len().saturating_sub(1);
    }
    (first, lens)
}

fn at<S: LineSource>(
    src: &S,
    width: u16,
    line: LineId,
    offs: &[usize],
    cache: &mut BlockCache,
) -> Vec<LineCell> {
    let mut out = Vec::new();
    let r = src
        .locate(width, line, offs, &BIG, cache, &mut out)
        .expect("locate");
    assert!(r.complete);
    out
}

fn reaches_into_the_pieces<S: LineSource>(src: &S) {
    let mut cache = BlockCache::new(DEFAULT_CACHE_BYTES);
    let (first, lens) = piece_lengths(src, &mut cache);
    for width in [80_u16, 7] {
        let second = first.saturating_add(1);
        let third = first.saturating_add(2);
        let joined = [10, lens[0] + 5, lens[0] + lens[1] + 7];
        let got = at(src, width, first, &joined, &mut cache);
        assert_eq!(got[0], at(src, width, first, &[10], &mut cache)[0]);
        assert_eq!(
            got[1],
            at(src, width, second, &[5], &mut cache)[0],
            "width {width}"
        );
        assert_eq!(
            got[2],
            at(src, width, third, &[7], &mut cache)[0],
            "width {width}"
        );
    }
}

#[test]
fn locate_reaches_into_the_pieces_that_continue_a_line() {
    let mut v = rig_with_long_line();
    let snap = v.engine.history_snapshot();
    reaches_into_the_pieces(&snap);
    let set = v.engine.screens();
    let lines = set
        .get(ScreenKey::Primary)
        .lines(set.tables())
        .expect("lines");
    reaches_into_the_pieces(&lines);
}

fn refuses_past_the_end<S: LineSource>(src: &S, line: LineId) {
    let mut cache = BlockCache::new(DEFAULT_CACHE_BYTES);
    let mut out = Vec::new();
    let r = src.locate(80, line, &[1_000], &BIG, &mut cache, &mut out);
    assert!(matches!(r, Err(ReadError::BadResume)), "got {r:?}");
}

#[test]
fn a_line_that_does_not_continue_still_refuses_an_offset_past_its_end() {
    let mut v = ERig::new(24, 80);
    v.feed("h\u{e9}llo w\u{f6}rld\r\n".as_bytes());
    v.push_lines(40);
    v.settle();
    let first = v.first_line();
    let snap = v.engine.history_snapshot();
    refuses_past_the_end(&snap, first);
    let set = v.engine.screens();
    let lines = set
        .get(ScreenKey::Primary)
        .lines(set.tables())
        .expect("lines");
    refuses_past_the_end(&lines, first);
}

fn budget_spans_the_pieces<S: LineSource>(src: &S) {
    let mut cache = BlockCache::new(DEFAULT_CACHE_BYTES);
    let (first, lens) = piece_lengths(src, &mut cache);
    let offs = [10, lens[0] + 5, lens[0] + lens[1] + 7];
    let small = LocateLimits {
        max_scan_bytes: 2_000,
    };
    let mut out = Vec::new();
    let r = src
        .locate(80, first, &offs, &small, &mut cache, &mut out)
        .expect("locate");
    assert!(!r.complete, "the pieces are far apart for this budget");
    assert_eq!(r.located, out.len());
    assert!(r.located >= 1 && r.located < offs.len());
    let rest: Vec<usize> = offs
        .get(r.located..)
        .expect("rest")
        .iter()
        .map(|o| o - r.next.byte)
        .collect();
    let more = at(
        src,
        80,
        LineId::ORIGIN.saturating_add(r.next.line - LineId::ORIGIN.get()),
        &rest,
        &mut cache,
    );
    assert_eq!(
        more.len(),
        rest.len(),
        "a second call, resumed from the token, finishes"
    );
}

#[test]
fn the_scan_budget_spans_the_pieces() {
    let mut v = rig_with_long_line();
    let snap = v.engine.history_snapshot();
    budget_spans_the_pieces(&snap);
    let set = v.engine.screens();
    let lines = set
        .get(ScreenKey::Primary)
        .lines(set.tables())
        .expect("lines");
    budget_spans_the_pieces(&lines);
}

/// Locates the last byte of the whole long line in calls of `budget` units; returns the calls
/// made and the cell found.
fn locate_end_in_steps<S: LineSource>(src: &S, budget: usize) -> (usize, LineCell) {
    let mut cache = BlockCache::new(DEFAULT_CACHE_BYTES);
    let (first, lens) = piece_lengths(src, &mut cache);
    let total = lens[0] + lens[1] + lens[2] - 1;
    let (mut line, mut offs, mut calls) = (first, vec![total], 0);
    loop {
        calls += 1;
        assert!(calls < 100, "resumption must progress");
        let mut out = Vec::new();
        let r = src
            .locate(
                80,
                line,
                &offs,
                &LocateLimits {
                    max_scan_bytes: budget,
                },
                &mut cache,
                &mut out,
            )
            .expect("locate");
        if r.complete {
            return (calls, out[0]);
        }
        assert!(out.is_empty());
        offs = offs.iter().map(|o| o - r.next.byte).collect();
        line = LineId::ORIGIN.saturating_add(r.next.line - LineId::ORIGIN.get());
    }
}

/// Adversarial: a joined line far longer than the budget, located at its end, finishes across
/// bounded calls, each walking a bounded number of pieces, and agrees with one unbounded call.
#[test]
fn a_far_offset_on_a_long_joined_line_finishes_across_bounded_calls() {
    let mut v = rig_with_long_line();
    let snap = v.engine.history_snapshot();
    let mut cache = BlockCache::new(DEFAULT_CACHE_BYTES);
    let (first, lens) = piece_lengths(&snap, &mut cache);
    let total = lens[0] + lens[1] + lens[2] - 1;
    let whole = at(&snap, 80, first, &[total], &mut cache)[0];
    let (calls, cell) = locate_end_in_steps(&snap, 10);
    assert!(calls >= 2, "the budget forces several calls, got {calls}");
    assert_eq!(cell, whole);
    let set = v.engine.screens();
    let lines = set
        .get(ScreenKey::Primary)
        .lines(set.tables())
        .expect("lines");
    assert_eq!(locate_end_in_steps(&lines, 10).1, whole);
}

/// Non-ASCII pieces cost their whole text to walk past, so the budget cannot be skipped by
/// putting the offset in a late piece.
#[test]
fn walking_past_non_ascii_pieces_is_charged_too() {
    let mut v = ERig::new(24, 80);
    v.feed(&"\u{e9}0123456789".repeat(200_000).into_bytes());
    v.feed(b"\r\n");
    v.push_lines(40);
    v.settle();
    let snap = v.engine.history_snapshot();
    let mut cache = BlockCache::new(DEFAULT_CACHE_BYTES);
    let first = snap.bounds().first_line;
    let mut out = Vec::new();
    let r = snap
        .locate(
            80,
            first,
            &[1 << 21],
            &LocateLimits {
                max_scan_bytes: 1_000,
            },
            &mut cache,
            &mut out,
        )
        .expect("locate");
    assert!(
        !r.complete,
        "a 1,000-unit budget cannot walk megabytes of text"
    );
    assert!(
        r.next.line > first.get(),
        "but it advanced past the first piece"
    );
}

/// A budget of one unit: every call still places an offset or walks a piece, so a resume loop
/// ends, and it finds what an unbounded call finds.
#[test]
fn a_one_unit_budget_still_ends_a_resume_loop() {
    let mut v = rig_with_long_line();
    let snap = v.engine.history_snapshot();
    let mut cache = BlockCache::new(DEFAULT_CACHE_BYTES);
    let (first, lens) = piece_lengths(&snap, &mut cache);
    let total = lens[0] + lens[1] + lens[2] - 1;
    let whole = at(&snap, 80, first, &[total], &mut cache)[0];
    assert_eq!(locate_end_in_steps(&snap, 1).1, whole);
    // several offsets in one piece, each far from the last
    let offs = [3_usize, 400_000, 900_000];
    let (mut line, mut rest, mut got, mut calls) = (first, offs.to_vec(), Vec::new(), 0);
    while !rest.is_empty() {
        calls += 1;
        assert!(calls < 100, "the loop must end");
        let mut out = Vec::new();
        let r = snap
            .locate(
                80,
                line,
                &rest,
                &LocateLimits { max_scan_bytes: 1 },
                &mut cache,
                &mut out,
            )
            .expect("locate");
        assert!(
            r.located >= 1 || r.next.line > line.get(),
            "a call makes progress"
        );
        got.extend(out);
        rest = rest[r.located..].iter().map(|o| o - r.next.byte).collect();
        line = LineId::ORIGIN.saturating_add(r.next.line - LineId::ORIGIN.get());
    }
    assert_eq!(got, at(&snap, 80, first, &offs, &mut cache));
}
