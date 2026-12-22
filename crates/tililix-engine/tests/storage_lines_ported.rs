//! The fork's line-API tests (`tests/lines.rs`) and cost counters on the engine.

mod history_support;
mod reader_support;
use reader_support::*;
use tililix_engine::storage::{
    BlockCache, HistorySnapshot, LineCell, LineResume, LocateLimits, Pos, ReadError, ReadLimits,
    RowSpan, DEFAULT_CACHE_BYTES,
};

const READ_CAP: usize = 1 << 22;

/// Every fifth line is long enough to wrap twice at 80 columns; the others are short.
fn text(n: usize) -> String {
    if n.is_multiple_of(5) {
        format!("{n} {}", "w".repeat(130))
    } else {
        format!("line {n:05}: the quick brown fox")
    }
}

fn rig() -> Rig {
    let mut r = Rig::new(24, 80).small_blocks(16);
    for n in 0..400 {
        r.line(&text(n));
    }
    r.s.settle(&r.t);
    r
}

fn lim(lines: usize, bytes: usize) -> ReadLimits {
    ReadLimits {
        max_lines: lines,
        max_bytes: bytes,
        max_blocks_decoded: 10_000,
    }
}

fn cache() -> BlockCache {
    BlockCache::new(DEFAULT_CACHE_BYTES)
}

/// Reads `lines` lines from `first` in pieces of at most `max_bytes`, resuming each time.
fn read_pieces(snap: &HistorySnapshot, first: Pos, lines: usize, max_bytes: usize) -> String {
    let (mut at, mut resume, mut out, mut c) =
        (first, LineResume::default(), String::new(), cache());
    let end = first.line.get() + lines as u64;
    for _ in 0..100_000 {
        if at.line.get() >= end {
            return out;
        }
        let want = usize::try_from(end - at.line.get()).unwrap();
        let before = out.len();
        let r = snap
            .read_lines(at, &lim(want, max_bytes), resume, &mut c, &mut out)
            .unwrap();
        assert_eq!(r.bytes, out.len() - before);
        assert!(
            r.bytes > 0 || r.next_line > at.line,
            "no progress at {at:?}"
        );
        (at, resume) = (
            Pos {
                line: r.next_line,
                off: 0,
            },
            r.next,
        );
    }
    panic!("read_lines did not finish");
}

/// The rows `line` spans at `width`, as `(first_row, rows)`.
fn rows_of(
    snap: &HistorySnapshot,
    width: u16,
    line: tililix_engine::storage::LineId,
) -> (u64, u32) {
    let s = snap
        .rows_of_lines(width, line..line.saturating_add(1), &mut cache())
        .unwrap();
    assert_ne!(s, RowSpan::PRUNED, "line {line:?} not indexed");
    (s.first_row, s.rows)
}

#[test]
fn read_lines_round_trips_text_and_counts_newlines() {
    let mut rig = rig();
    let snap = rig.s.history();
    let b = snap.bounds();
    let history = b.sealed_end.get() - b.first_line.get();
    assert!(history >= 350, "history lines: {history}");
    let first = Pos {
        line: b.first_line,
        off: 0,
    };
    let mut out = String::new();
    let read = snap
        .read_lines(
            first,
            &lim(history as usize, READ_CAP),
            LineResume::default(),
            &mut cache(),
            &mut out,
        )
        .unwrap();
    let oracle: String = (0..history as usize).map(|n| text(n) + "\n").collect();
    assert_eq!(out, oracle);
    assert_eq!(read.lines as u64, history);
    assert_eq!(read.bytes, oracle.len());
    assert_eq!(out.matches('\n').count() as u64, history);
    assert_eq!(read.next_line, b.sealed_end);

    let mut head = String::new();
    let part = snap
        .read_lines(
            first,
            &lim(7, READ_CAP),
            LineResume::default(),
            &mut cache(),
            &mut head,
        )
        .unwrap();
    assert_eq!(
        (part.lines, part.next_line),
        (7, id_at(b.first_line.get() + 7))
    );
    let at = Pos {
        line: part.next_line,
        off: 0,
    };
    snap.read_lines(at, &lim(3, READ_CAP), part.next, &mut cache(), &mut head)
        .unwrap();
    assert_eq!(head, oracle[..head.len()]);
    assert_eq!(head.matches('\n').count(), 10);
}

#[test]
fn read_lines_resumes_across_a_long_wrapped_line() {
    let mut rig = Rig::new(24, 80).small_blocks(16);
    for n in 0..30 {
        rig.line(&text(n));
    }
    let long: String = (0..6_000)
        .map(|i| char::from(b'a' + (i % 26) as u8))
        .collect();
    rig.line(&long);
    for n in 30..120 {
        rig.line(&text(n));
    }
    rig.s.settle(&rig.t);
    let snap = rig.s.history();
    let b = snap.bounds();
    let history = (b.sealed_end.get() - b.first_line.get()) as usize;
    let first = Pos {
        line: b.first_line,
        off: 0,
    };
    let whole = read_pieces(&snap, first, history, READ_CAP);
    let pieces = read_pieces(&snap, first, history, 300);
    assert_eq!(pieces, whole);
    assert!(whole.contains(&format!("{long}\n")));
}

#[test]
fn locate_bytes_agrees_with_row_line_and_lines_rows() {
    let mut rig = rig();
    let snap = rig.s.history();
    converge(&snap, 80, 1 << 20);
    let first = snap.first_line();
    let line = id_at(first.get() + 5);
    let (start, rows) = rows_of(&snap, 80, line);
    assert_eq!(rows, 2);
    let offsets = [0usize, 79, 80, 131];
    let mut cells = Vec::new();
    let got = snap
        .locate(
            80,
            line,
            &offsets,
            &LocateLimits {
                max_scan_bytes: 1 << 20,
            },
            &mut cache(),
            &mut cells,
        )
        .unwrap();
    assert!(got.complete);
    assert_eq!(got.located, 4);
    let at = |row, col| LineCell::At {
        row,
        col,
        clipped: false,
    };
    assert_eq!(
        cells,
        [
            at(start, 0),
            at(start, 79),
            at(start + 1, 0),
            at(start + 1, 51)
        ]
    );
    for cell in &cells {
        let LineCell::At { row, .. } = *cell else {
            panic!("pruned cell")
        };
        assert_eq!(
            snap.line_of_row(80, row, &mut cache())
                .unwrap()
                .map(|(l, _)| l),
            Some(line)
        );
    }
    for i in 0..120 {
        let l = id_at(first.get() + i);
        let (s, n) = rows_of(&snap, 80, l);
        assert_eq!(snap.line_of_row(80, s, &mut cache()).unwrap(), Some((l, 0)));
        assert_eq!(
            snap.line_of_row(80, s + u64::from(n) - 1, &mut cache())
                .unwrap(),
            Some((l, n - 1))
        );
    }
    let far = id_at(snap.sealed_end().get() + 1_000);
    assert_eq!(
        snap.rows_of_lines(80, far..far.saturating_add(1), &mut cache())
            .unwrap(),
        RowSpan::PRUNED
    );

    // a tiny scan budget stops early, after the first offset (a call always places one, so a
    // resume loop ends); a larger one completes with the same cell
    let mut one = Vec::new();
    let early = snap
        .locate(
            80,
            line,
            &[131, 132],
            &LocateLimits { max_scan_bytes: 1 },
            &mut cache(),
            &mut one,
        )
        .unwrap();
    assert!(!early.complete);
    assert_eq!(early.located, 1);
    assert_eq!(
        one,
        [at(start + 1, 51)],
        "the first offset is placed whatever it costs"
    );
    one.clear();
    let rest = snap
        .locate(
            80,
            line,
            &[131],
            &LocateLimits {
                max_scan_bytes: 100,
            },
            &mut cache(),
            &mut one,
        )
        .unwrap();
    assert!(rest.complete);
    assert_eq!(one, [at(start + 1, 51)]);
    // offsets must ascend; a line the snapshot does not hold yet is `NotSealed`
    one.clear();
    let l = LocateLimits {
        max_scan_bytes: 100,
    };
    assert!(matches!(
        snap.locate(80, line, &[5, 3], &l, &mut cache(), &mut one),
        Err(ReadError::BadResume)
    ));
    assert!(matches!(
        snap.locate(80, far, &[0], &l, &mut cache(), &mut one),
        Err(ReadError::NotSealed { .. })
    ));
}

#[test]
fn a_view_names_its_first_and_last_line() {
    let mut rig = rig();
    let snap = rig.s.history();
    converge(&snap, 80, 1 << 20);
    let mut out = Vec::new();
    snap.view_lines(80, 10, 5, &mut cache(), &mut out).unwrap();
    let line_of = |row| snap.line_of_row(80, row, &mut cache()).unwrap().unwrap().0;
    assert_eq!(out.first().map(|w| w.line), Some(line_of(10)));
    assert_eq!(out.last().map(|w| w.line), Some(line_of(14)));
    out.clear();
    snap.view_lines(80, 10, 0, &mut cache(), &mut out).unwrap();
    assert!(out.is_empty(), "an empty view");
}

#[test]
fn row_line_and_lines_rows_are_inverse_after_a_width_resize() {
    let mut rig = rig();
    rig.resize(24, 53, true, false);
    let snap = rig.s.history();
    converge(&snap, 53, 1 << 20);
    let first = snap.first_line();
    for n in (0..250u64).step_by(7) {
        let line = id_at(first.get() + n);
        let (start, rows) = rows_of(&snap, 53, line);
        assert_eq!(
            snap.line_of_row(53, start, &mut cache()).unwrap(),
            Some((line, 0))
        );
        assert_eq!(
            snap.line_of_row(53, start + u64::from(rows) - 1, &mut cache())
                .unwrap(),
            Some((line, rows - 1))
        );
        if n.is_multiple_of(5) {
            let len = text(n as usize).len();
            assert_eq!(u64::from(rows), ((len - 1) / 53 + 1) as u64);
            let mut cell = Vec::new();
            snap.locate(
                53,
                line,
                &[len - 1],
                &LocateLimits {
                    max_scan_bytes: 1 << 20,
                },
                &mut cache(),
                &mut cell,
            )
            .unwrap();
            let want = LineCell::At {
                row: start + ((len - 1) / 53) as u64,
                col: ((len - 1) % 53) as u16,
                clipped: false,
            };
            assert_eq!(cell, [want]);
        }
    }
}

#[test]
fn line_state_is_monotonic_across_output_ed3_and_ris() {
    let mut rig = Rig::new(24, 80).small_blocks(16);
    let mut prev = rig.s.history_state();
    let mut step = |rig: &mut Rig, act: &dyn Fn(&mut Rig)| {
        act(rig);
        rig.s.settle(&rig.t);
        let now = rig.s.history_state();
        assert!(now.first_line >= prev.first_line, "first_line went back");
        assert!(now.frozen_end >= prev.frozen_end, "frozen_end went back");
        assert!(now.clear_epoch >= prev.clear_epoch);
        assert!(now.first_line <= now.frozen_end);
        std::mem::replace(&mut prev, now)
    };
    let fill = |rig: &mut Rig| {
        for n in 0..100 {
            rig.line(&text(n));
        }
    };
    step(&mut rig, &|_| {});
    step(&mut rig, &fill);
    let filled = rig.s.history_state();
    assert!(filled.lines > 0 && filled.frozen_end > filled.first_line);
    step(&mut rig, &|r| r.s.erase_scrollback());
    let erased = rig.s.history_state();
    assert_eq!(erased.lines, 0);
    assert!(
        erased.first_line >= filled.frozen_end,
        "ED3 reused line ids"
    );
    assert!(erased.clear_epoch > filled.clear_epoch);
    step(&mut rig, &fill);
    let again = rig.s.history_state();
    assert!(again.lines > 0 && again.first_line >= erased.first_line);
    step(&mut rig, &|r| r.s.reset());
    let reset = rig.s.history_state();
    assert_eq!(reset.lines, 0);
    assert!(reset.first_line >= again.frozen_end, "RIS reused line ids");
    assert!(reset.clear_epoch > again.clear_epoch);
}

/// The fork's `line_edits` of a quiet terminal are empty; here a quiet screen posts no notice and
/// no anchor event.
#[test]
fn a_quiet_screen_posts_no_notice_and_no_anchor_event() {
    let mut rig = rig();
    let a = rig
        .s
        .track(
            at(&rig.s, 3, 0),
            tililix_engine::storage::AnchorPolicy::DropOnChange,
        )
        .unwrap();
    let (mut notices, mut events) = (Vec::new(), Vec::new());
    let flags = rig.s.take_history_events(&mut notices, &mut events);
    assert_eq!(flags, tililix_engine::storage::EventFlags::default());
    assert!(notices.is_empty() && events.is_empty());
    assert!(matches!(
        rig.s.anchor_pos(a),
        tililix_engine::storage::AnchorState::At(_)
    ));
}

#[test]
fn a_pruned_line_gives_the_pruned_cell() {
    let mut rig = Rig::new(24, 80).small_blocks(16);
    rig.s.set_history_budget(budget_lines(100));
    for n in 0..3_000 {
        rig.line(&text(n));
    }
    rig.s.settle(&rig.t);
    let snap = rig.s.history();
    let first = snap.first_line();
    assert!(first.get() > 0, "nothing was pruned");
    converge(&snap, 80, 1 << 20);
    let gone = id_at(first.get() - 1);

    let mut cells = Vec::new();
    let got = snap
        .locate(
            80,
            gone,
            &[0, 3],
            &LocateLimits {
                max_scan_bytes: 100,
            },
            &mut cache(),
            &mut cells,
        )
        .unwrap();
    assert_eq!(got.located, 2);
    assert_eq!(cells, [LineCell::Pruned; 2]);
    assert_eq!(
        snap.rows_of_lines(80, gone..first, &mut cache()).unwrap(),
        RowSpan::PRUNED
    );

    let (mut out, mut oldest) = (String::new(), String::new());
    let read = snap
        .read_lines(
            Pos { line: gone, off: 0 },
            &lim(1, READ_CAP),
            LineResume::default(),
            &mut cache(),
            &mut out,
        )
        .unwrap();
    assert_eq!(read.lines, 1);
    snap.read_lines(
        Pos {
            line: first,
            off: 0,
        },
        &lim(1, READ_CAP),
        LineResume::default(),
        &mut cache(),
        &mut oldest,
    )
    .unwrap();
    assert_eq!(
        out, oldest,
        "a read from a pruned line starts at the oldest kept one"
    );
}

#[test]
fn read_lines_refuses_a_budget_it_cannot_allocate() {
    let mut rig = Rig::new(24, 80).small_blocks(16);
    for n in 0..50 {
        rig.line(&text(n));
    }
    rig.s.settle(&rig.t);
    let snap = rig.s.history();
    let mut out = String::from("keep");
    for max_bytes in [usize::MAX, tililix_engine::storage::MAX_READ_BYTES + 1] {
        let r = snap.read_lines(
            Pos {
                line: snap.first_line(),
                off: 0,
            },
            &lim(10, max_bytes),
            LineResume::default(),
            &mut cache(),
            &mut out,
        );
        assert!(matches!(r, Err(ReadError::BudgetTooLarge)));
    }
    assert_eq!(out, "keep");
}

/// Catches: the cost tests of the fork's `lines_cost.rs` on the engine's counters: a scan decodes
/// each sealed block once and a repeat decodes none.
#[test]
fn a_full_scan_of_sealed_history_decodes_each_block_once() {
    let mut rig = rig();
    let snap = rig.s.history();
    let b = snap.bounds();
    let lines = b.sealed_end.get() - b.first_line.get();
    let mut c = cache();
    let mut out = String::new();
    snap.read_lines(
        Pos {
            line: b.first_line,
            off: 0,
        },
        &lim(lines as usize, READ_CAP),
        LineResume::default(),
        &mut c,
        &mut out,
    )
    .unwrap();
    assert_eq!(c.decodes(), lines / 16, "blocks of 16 lines");
    // a second read of the same range decodes nothing
    let (before, mut again) = (c.decodes(), String::new());
    snap.read_lines(
        Pos {
            line: b.first_line,
            off: 0,
        },
        &lim(lines as usize, READ_CAP),
        LineResume::default(),
        &mut c,
        &mut again,
    )
    .unwrap();
    assert_eq!((c.decodes(), again), (before, out));
}

#[test]
fn locating_inside_a_converged_width_decodes_at_most_one_block() {
    let mut rig = rig();
    let snap = rig.s.history();
    converge(&snap, 80, 1 << 20);
    let line = id_at(snap.first_line().get() + 200);
    let mut c = cache();
    let mut out = Vec::new();
    snap.locate(
        80,
        line,
        &[0, 131],
        &LocateLimits {
            max_scan_bytes: 1 << 20,
        },
        &mut c,
        &mut out,
    )
    .unwrap();
    assert!(c.decodes() <= 1, "{}", c.decodes());
}
