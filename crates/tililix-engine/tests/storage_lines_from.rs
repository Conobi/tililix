//! `Screen::lines_from`: a bounded copy of the unsealed part that still reads the lines it holds.

mod history_support;
mod reader_support;
use reader_support::*;
use tililix_engine::storage::{
    BlockCache, FreezeLimits, LineResume, Pos, ReadError, ReadLimits, DEFAULT_CACHE_BYTES,
};

/// A rig with `n` plain lines in the closed, unsealed tail (blocks never seal by line count).
fn rig_with_tail(n: usize) -> Rig {
    let mut rig = Rig::new(4, 20);
    let limits = FreezeLimits {
        max_staged_bytes: 1 << 24,
        batch_rows: 4,
        seal_lines: 1 << 20,
        compress_at_seal: false,
        ..*rig.s.frozen().limits()
    };
    rig.s.frozen_mut().set_limits(limits);
    for i in 0..n {
        rig.line(&format!("row {i:04}"));
    }
    rig
}

fn read(rig: &Rig, from: Pos, lines: &tililix_engine::storage::ScreenLines) -> String {
    let mut cache = BlockCache::new(DEFAULT_CACHE_BYTES);
    let mut out = String::new();
    let lim = ReadLimits {
        max_lines: usize::MAX,
        max_bytes: 1 << 24,
        max_blocks_decoded: 64,
    };
    let _ = rig;
    lines
        .read_lines(from, &lim, LineResume::default(), &mut cache, &mut out)
        .expect("read");
    out
}

/// Catches: a bounded copy that still copies the whole tail, the failure of a 2,000,000-line
/// stage costing tens of milliseconds per word press.
#[test]
fn a_bounded_copy_stops_at_its_byte_budget_and_keeps_the_line_asked_for() {
    let rig = rig_with_tail(2_000);
    let hs = rig.s.history_state();
    let first = hs.sealed_end;
    assert!(
        hs.frozen_end.get() - first.get() >= 1_900,
        "a large closed tail"
    );
    let whole = rig.s.lines(&rig.t).unwrap().bounds().end_line;
    let lines = rig.s.lines_from(&rig.t, first, 4096).unwrap();
    let end = lines.bounds().end_line;
    let held = end.get() - first.get();
    // `LineText` is a few dozen bytes plus the 8-byte text: 4 KiB holds tens of lines, not 2,000.
    assert!((1..=200).contains(&held), "held {held} lines");
    assert!(end < whole);
    let text = read(
        &rig,
        Pos {
            line: first,
            off: 0,
        },
        &lines,
    );
    assert!(text.starts_with(&format!("row {:04}\n", first.get() - hs.first_line.get())));
    assert_eq!(text.lines().count() as u64, held);
}

#[test]
fn the_line_asked_for_is_copied_even_when_it_exceeds_the_budget() {
    let rig = rig_with_tail(50);
    let first = rig.s.history_state().sealed_end;
    let lines = rig.s.lines_from(&rig.t, first, 0).unwrap();
    assert_eq!(lines.bounds().end_line.get() - first.get(), 1);
}

#[test]
fn a_copy_that_starts_inside_the_tail_leaves_the_earlier_lines_absent() {
    let rig = rig_with_tail(40);
    let hs = rig.s.history_state();
    let from = hs.sealed_end.saturating_add(30);
    let lines = rig.s.lines_from(&rig.t, from, 1 << 20).unwrap();
    let mut cache = BlockCache::new(DEFAULT_CACHE_BYTES);
    let before = Pos {
        line: hs.sealed_end.saturating_add(29),
        off: 0,
    };
    let mut out = String::new();
    let lim = ReadLimits {
        max_lines: 1,
        max_bytes: 1 << 20,
        max_blocks_decoded: 8,
    };
    let r = lines.read_lines(before, &lim, LineResume::default(), &mut cache, &mut out);
    assert!(
        matches!(r, Ok(ref x) if x.lines == 0) || matches!(r, Err(ReadError::NotSealed { .. }))
    );
    assert_eq!(out, "", "a line before the copy reads as absent");
    let text = read(&rig, Pos { line: from, off: 0 }, &lines);
    let whole = read(
        &rig,
        Pos { line: from, off: 0 },
        &rig.s.lines(&rig.t).unwrap(),
    );
    assert_eq!(
        text, whole,
        "from the copy's first line on it is the same text"
    );
}

#[test]
fn an_unbounded_budget_equals_the_whole_copy() {
    let mut rig = rig_with_tail(30);
    rig.line(&"w".repeat(45)); // wraps into live rows
    let a = rig.s.lines(&rig.t).unwrap();
    let hs = rig.s.history_state();
    let b = rig.s.lines_from(&rig.t, hs.first_line, usize::MAX).unwrap();
    assert_eq!(a.bounds().end_line, b.bounds().end_line);
    let first = Pos {
        line: a.bounds().first_line,
        off: 0,
    };
    assert_eq!(read(&rig, first, &a), read(&rig, first, &b));
}
