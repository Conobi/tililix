//! The fork's line index through the safe wrappers: text round trips, resumed
//! reads, byte locations, counters across clears, edits and pruning.

#![deny(unsafe_code)]

use tililix_vt::lines::{LineEdit, LineState, ROW_PRUNED};
use tililix_vt::{LineCell, LineResume, Terminal};

const COLS: usize = 80;
const ROWS: usize = 24;
const CATCH_UP_LIMIT: u32 = 10_000;
/// A byte budget no test text reaches.
const READ_CAP: usize = 1 << 22;

/// Calls until the index reaches the active area; a flood needs a few calls.
/// The first and last absolute row of a history line, from the line sweep:
/// the line ends on the row before the next line starts.
fn rows_of(term: &Terminal, line: u64) -> Rows {
    let mut starts = [0u64; 2];
    term.lines_rows(&[line, line + 1], &mut starts)
        .expect("lines_rows");
    assert!(
        starts[0] != ROW_PRUNED && starts[1] != ROW_PRUNED,
        "line {line} not indexed"
    );
    Rows {
        start_row: starts[0],
        end_row: starts[1] - 1,
    }
}

struct Rows {
    start_row: u64,
    end_row: u64,
}

fn ready(term: &Terminal) -> LineState {
    for _ in 0..CATCH_UP_LIMIT {
        let state = term.line_state().expect("line state");
        if state.index_ready {
            return state;
        }
    }
    panic!("the index never caught up in {CATCH_UP_LIMIT} calls");
}

/// Line `n` as typed: every fifth one is long enough to soft-wrap.
fn text(n: usize) -> String {
    if n.is_multiple_of(5) {
        format!("{n} {}", "w".repeat(130))
    } else {
        format!("line {n:05}: the quick brown fox")
    }
}

fn feed_lines(term: &mut Terminal, range: std::ops::Range<usize>) {
    for n in range {
        term.feed(format!("{}\r\n", text(n)).as_bytes());
    }
}

fn unlimited() -> Terminal {
    Terminal::new(ROWS, COLS, 0).expect("terminal")
}

/// Reads every history line from `first_line` in budgeted calls, following
/// `next_line`/`next`, and returns the text.
fn read_all(term: &Terminal, first_line: u64, lines: u64, max_bytes: usize) -> Vec<u8> {
    let mut out = Vec::new();
    let (mut line, mut resume) = (first_line, None::<LineResume>);
    let end = first_line + lines;
    for _ in 0..100_000 {
        if line >= end {
            return out;
        }
        let before = out.len();
        let read = term
            .read_lines(
                line,
                resume.as_ref(),
                (end - line) as usize,
                max_bytes,
                &mut out,
            )
            .expect("read_lines");
        assert_eq!(read.bytes as usize, out.len() - before);
        assert!(
            read.bytes > 0 || read.next_line > line || read.rows_formatted > 0,
            "no progress at line {line}"
        );
        (line, resume) = (read.next_line, Some(read.next));
    }
    panic!("read_lines did not finish");
}

#[test]
fn read_lines_round_trips_text_and_counts_newlines() {
    let mut term = unlimited();
    feed_lines(&mut term, 0..400);
    let state = ready(&term);
    let history = state.end_line - state.first_line;
    assert!(history >= 370, "history lines: {history}");

    let mut out = Vec::new();
    let read = term
        .read_lines(state.first_line, None, history as usize, READ_CAP, &mut out)
        .expect("read_lines");
    let oracle: String = (0..history as usize).map(|n| text(n) + "\n").collect();
    assert_eq!(String::from_utf8(out.clone()).expect("utf-8"), oracle);
    assert_eq!(read.lines, history);
    assert_eq!(read.bytes as usize, oracle.len());
    assert_eq!(
        out.iter().filter(|&&b| b == b'\n').count() as u64,
        read.lines
    );
    assert_eq!(read.next_line, state.end_line);

    // A line budget stops at a line end and the next call goes on from there.
    let mut head = Vec::new();
    let part = term
        .read_lines(state.first_line, None, 7, READ_CAP, &mut head)
        .expect("read_lines");
    assert_eq!(part.lines, 7);
    assert_eq!(part.next_line, state.first_line + 7);
    term.read_lines(part.next_line, Some(&part.next), 3, READ_CAP, &mut head)
        .expect("read_lines");
    assert_eq!(head, oracle.as_bytes()[..head.len()]);
    assert_eq!(head.iter().filter(|&&b| b == b'\n').count(), 10);
}

#[test]
fn read_lines_resumes_across_a_long_wrapped_line() {
    let mut term = unlimited();
    feed_lines(&mut term, 0..30);
    let long: String = (0..6_000)
        .map(|i| char::from(b'a' + (i % 26) as u8))
        .collect();
    term.feed(format!("{long}\r\n").as_bytes());
    feed_lines(&mut term, 30..120);
    let state = ready(&term);
    let history = state.end_line - state.first_line;

    let mut whole = Vec::new();
    term.read_lines(
        state.first_line,
        None,
        history as usize,
        READ_CAP,
        &mut whole,
    )
    .expect("read_lines");
    let pieces = read_all(&term, state.first_line, history, 300);
    assert_eq!(pieces, whole);
    let whole = String::from_utf8(whole).expect("utf-8");
    assert!(whole.contains(&format!("{long}\n")));
}

#[test]
fn locate_bytes_agrees_with_row_line_and_lines_rows() {
    let mut term = unlimited();
    feed_lines(&mut term, 0..200);
    let state = ready(&term);

    // Line 5 is "5 www...": 132 bytes over two rows.
    let line = state.first_line + 5;
    let rows = rows_of(&term, line);
    assert_eq!(rows.end_row, rows.start_row + 1);
    let offsets = [0u64, 79, 80, 131];
    let mut cells = [LineCell::Pruned; 4];
    let got = term
        .locate_bytes(line, &offsets, None, 100, &mut cells)
        .expect("locate")
        .expect("line exists");
    assert!(got.complete);
    assert_eq!(got.located, 4);
    let at = |row, col| LineCell::At { row, col };
    assert_eq!(
        cells,
        [
            at(rows.start_row, 0),
            at(rows.start_row, 79),
            at(rows.start_row + 1, 0),
            at(rows.start_row + 1, 51),
        ]
    );
    for cell in cells {
        let LineCell::At { row, .. } = cell else {
            panic!("pruned cell")
        };
        assert_eq!(term.row_line(row).expect("row_line"), Some(line));
    }

    // The sweep agrees with the single lookups, unknown lines included.
    let lines: Vec<u64> = (0..120).map(|i| state.first_line + i).collect();
    let mut starts = vec![0u64; lines.len()];
    term.lines_rows(&lines, &mut starts).expect("lines_rows");
    for (line, start) in lines.iter().zip(&starts) {
        let rows = rows_of(&term, *line);
        assert_eq!(rows.start_row, *start);
        assert_eq!(
            term.row_line(rows.start_row).expect("row_line"),
            Some(*line)
        );
        assert_eq!(term.row_line(rows.end_row).expect("row_line"), Some(*line));
    }
    let mut far = [0u64; 1];
    term.lines_rows(&[state.end_line + 1_000], &mut far)
        .expect("lines_rows");
    assert_eq!(far[0], ROW_PRUNED);
    assert!(term.lines_rows(&lines, &mut starts[..3]).is_err());

    // A small row budget stops short, and the resume token finishes the job.
    let mut one = [LineCell::Pruned; 1];
    let first = term
        .locate_bytes(line, &[131], None, 1, &mut one)
        .expect("locate")
        .expect("line exists");
    assert!(!first.complete);
    assert_eq!(first.located, 0);
    let rest = term
        .locate_bytes(line, &[131], Some(&first.next), 100, &mut one)
        .expect("locate")
        .expect("line exists");
    assert!(rest.complete);
    assert_eq!(one[0], at(rows.start_row + 1, 51));

    // Too small an output buffer is an error, and a missing line is None.
    assert!(term
        .locate_bytes(line, &offsets, None, 100, &mut one)
        .is_err());
    assert!(term
        .locate_bytes(state.end_line + 1_000, &[0], None, 100, &mut one)
        .expect("locate")
        .is_none());
}

#[test]
fn a_view_names_its_first_and_last_line_and_cells_count_from_the_live_rows() {
    let mut term = unlimited();
    feed_lines(&mut term, 0..400);
    let pruned = ready(&term).rows_pruned;
    let (first, last) = term.view_lines(pruned, 10, 5).expect("a view");
    assert_eq!(Some(first), term.row_line(pruned + 10).expect("row_line"));
    assert_eq!(Some(last), term.row_line(pruned + 14).expect("row_line"));
    assert_eq!(term.view_lines(pruned, 0, 0), None, "an empty view");
    assert_eq!(LineCell::At { row: 12, col: 3 }.on_screen(10), Some((2, 3)));
    assert_eq!(LineCell::At { row: 9, col: 3 }.on_screen(10), None);
    assert_eq!(LineCell::Pruned.on_screen(0), None);
}

#[test]
fn row_line_and_lines_rows_are_inverse_after_a_width_resize() {
    let mut term = unlimited();
    term.set_lazy_reflow(false);
    feed_lines(&mut term, 0..300);
    term.resize(ROWS, 50).expect("resize");
    let state = ready(&term);
    for n in (0..250).step_by(7) {
        let line = state.first_line + n;
        let rows = rows_of(&term, line);
        assert_eq!(term.row_line(rows.start_row).expect("row_line"), Some(line));
        assert_eq!(term.row_line(rows.end_row).expect("row_line"), Some(line));
        if n % 5 == 0 {
            // "n www...": 130 w's behind the number, 50 columns per row.
            let len = text(n as usize).len() as u64;
            assert_eq!(rows.end_row - rows.start_row, (len - 1) / 50);
            let mut cell = [LineCell::Pruned; 1];
            term.locate_bytes(line, &[len - 1], None, 100, &mut cell)
                .expect("locate")
                .expect("line exists");
            let want = LineCell::At {
                row: rows.end_row,
                col: ((len - 1) % 50) as u32,
            };
            assert_eq!(cell[0], want);
        }
    }
}

#[test]
fn line_state_is_monotonic_across_output_ed3_and_ris() {
    let mut term = unlimited();
    let mut prev = ready(&term);
    let step = |term: &mut Terminal, bytes: &[u8], prev: &mut LineState| {
        term.feed(bytes);
        let now = ready(term);
        assert!(now.first_line >= prev.first_line, "first_line went back");
        assert!(now.end_line >= prev.end_line, "end_line went back");
        assert!(now.rows_pruned >= prev.rows_pruned, "rows_pruned went back");
        assert!(now.edit_seq >= prev.edit_seq, "edit_seq went back");
        assert!(now.first_line <= now.end_line);
        let before = *prev;
        *prev = now;
        (before, now)
    };
    let mut batch = String::new();
    for n in 0..100 {
        batch.push_str(&text(n));
        batch.push_str("\r\n");
    }
    let (_, filled) = step(&mut term, batch.as_bytes(), &mut prev);
    assert!(filled.history_rows > 0);
    assert!(filled.end_line > filled.first_line);

    let (_, erased) = step(&mut term, b"\x1b[3J", &mut prev);
    assert_eq!(erased.history_rows, 0);
    assert!(erased.first_line >= filled.end_line, "ED3 reused line ids");

    let (_, again) = step(&mut term, batch.as_bytes(), &mut prev);
    assert!(again.history_rows > 0);
    assert!(again.first_line >= erased.first_line);

    let (_, reset) = step(&mut term, b"\x1bc", &mut prev);
    assert_eq!(reset.history_rows, 0);
    assert!(reset.first_line >= again.end_line, "RIS reused line ids");
    assert!(reset.rows_pruned >= again.history_rows);
}

#[test]
fn line_edits_of_a_quiet_terminal_are_empty() {
    let mut term = unlimited();
    feed_lines(&mut term, 0..300);
    let state = ready(&term);
    assert_eq!(state.edit_seq, 0);
    assert!(!state.edits_overflowed);
    let mut buf = [LineEdit::EMPTY; 20];
    assert_eq!(term.line_edits(0, &mut buf).expect("edits"), 0);
    assert_eq!(term.line_edits(state.edit_seq, &mut buf).expect("edits"), 0);
    assert_eq!(term.line_edits(0, &mut []).expect("edits"), 0);
    assert_eq!(buf, [LineEdit::EMPTY; 20]);
    assert!(!ready(&term).edits_overflowed);
}

#[test]
fn a_pruned_line_gives_the_pruned_cell() {
    let mut term = Terminal::new(ROWS, COLS, 100).expect("terminal");
    feed_lines(&mut term, 0..3_000);
    let state = ready(&term);
    assert!(state.rows_pruned > 0, "nothing was pruned: {state:?}");
    let gone = state.first_line - 1;

    let mut cells = [LineCell::At { row: 0, col: 0 }; 2];
    let got = term
        .locate_bytes(gone, &[0, 3], None, 100, &mut cells)
        .expect("locate")
        .expect("pruned line answers");
    assert_eq!(got.located, 2);
    assert_eq!(cells, [LineCell::Pruned; 2]);
    let mut starts = [0u64];
    term.lines_rows(&[gone], &mut starts).expect("lines_rows");
    assert_eq!(starts[0], ROW_PRUNED);

    // Reading from a pruned line starts at the oldest live one.
    let mut out = Vec::new();
    let read = term
        .read_lines(gone, None, 1, READ_CAP, &mut out)
        .expect("read_lines");
    assert_eq!(read.lines, 1);
    let mut oldest = Vec::new();
    term.read_lines(state.first_line, None, 1, READ_CAP, &mut oldest)
        .expect("read_lines");
    assert_eq!(out, oldest);
    let live = rows_of(&term, state.first_line);
    assert_eq!(live.start_row, state.rows_pruned.max(live.start_row));
}

#[test]
fn read_lines_refuses_a_budget_it_cannot_allocate() {
    let mut term = unlimited();
    feed_lines(&mut term, 0..50);
    let state = ready(&term);
    let mut out = b"keep".to_vec();
    for max_bytes in [usize::MAX, tililix_vt::lines::MAX_READ_BYTES + 1] {
        assert!(term
            .read_lines(state.first_line, None, 10, max_bytes, &mut out)
            .is_err());
    }
    assert_eq!(out, b"keep");
}
