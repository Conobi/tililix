//! Lazy reflow against real libghostty-vt: a lazy terminal drained by steps ends where an
//! eager one does, stale rows read as clipped or padded cells, and nothing reads past a
//! stale page's width.

#![deny(unsafe_code)]

use std::time::Instant;
use tililix_vt::reader::RowText;
use tililix_vt::Terminal;

const ROWS: usize = 24;
/// Steps never need more than this many calls for the histories below.
const STEP_LIMIT: u32 = 200_000;

/// Line `n`: lengths from 3 to about 450 columns, with wide, accented and blank lines
/// mixed in, so every width in the tests wraps some lines and not others.
fn line(n: usize) -> String {
    match n % 11 {
        0 => String::new(),
        3 => format!("{n:06} 日本語のテキスト {}", "ü".repeat(n % 97 + 40)),
        n11 => format!("{n:06} {}", "w".repeat(n11 * 41 % 450)),
    }
}

fn feed_lines(term: &mut Terminal, count: usize) {
    let mut chunk = String::new();
    for n in 0..count {
        chunk.push_str(&line(n));
        chunk.push_str("\r\n");
        if chunk.len() > (1 << 19) {
            term.feed(chunk.as_bytes());
            chunk.clear();
        }
    }
    term.feed(chunk.as_bytes());
}

/// An unlimited-history terminal, lazy or eager, holding `count` lines at `cols` columns.
fn terminal(cols: usize, count: usize, lazy: bool) -> Terminal {
    let mut term = Terminal::new(ROWS, cols, 0).expect("terminal");
    term.set_lazy_reflow(lazy);
    feed_lines(&mut term, count);
    term
}

/// Every row of the screen, in order.
fn all_rows(term: &Terminal) -> RowText {
    let mut out = RowText::new();
    term.read_rows(0..term.total_rows(), &mut out)
        .expect("rows");
    out
}

/// The rows joined into logical lines by their wrap flags, trailing empty lines dropped.
fn logical_lines(rows: &RowText) -> Vec<Vec<u8>> {
    let mut lines = Vec::new();
    let mut current = Vec::new();
    for i in 0..rows.rows() {
        current.extend_from_slice(rows.row(i));
        if !rows.wrapped[i] {
            lines.push(std::mem::take(&mut current));
        }
    }
    lines.push(current);
    while lines.last().is_some_and(Vec::is_empty) {
        lines.pop();
    }
    lines
}

/// Steps until idle. A step that changed the row count must change the layout generation.
fn drain(term: &mut Terminal) -> u32 {
    for steps in 1..=STEP_LIMIT {
        let before = term.reflow_state();
        let step = term.reflow_step(2_000, 6).expect("step");
        if step.rows_delta != 0 {
            let after = term.reflow_state();
            assert!(
                after.layout_generation > before.layout_generation,
                "rows changed by {} but the layout generation stayed at {}",
                step.rows_delta,
                before.layout_generation
            );
            assert_eq!(after.resize_generation, before.resize_generation);
        }
        if !step.pending {
            return steps;
        }
    }
    panic!("the reflow never ended");
}

#[test]
fn lazy_and_eager_terminals_agree_after_draining() {
    let mut lazy = terminal(200, 40_000, true);
    let mut eager = terminal(200, 40_000, false);
    for cols in [60, 130, 60] {
        lazy.resize(ROWS, cols).expect("lazy resize");
        eager.resize(ROWS, cols).expect("eager resize");
    }
    assert!(lazy.reflow_state().stale_rows > 0, "nothing was left lazy");
    assert_eq!(eager.reflow_state().stale_rows, 0);
    drain(&mut lazy);
    assert_eq!(lazy.reflow_state().stale_rows, 0);

    let (a, b) = (
        logical_lines(&all_rows(&lazy)),
        logical_lines(&all_rows(&eager)),
    );
    assert_eq!(a.len(), b.len(), "logical line counts differ");
    for (i, (x, y)) in a.iter().zip(&b).enumerate() {
        assert_eq!(
            String::from_utf8_lossy(x),
            String::from_utf8_lossy(y),
            "logical line {i}"
        );
    }
}

#[test]
fn a_selection_copy_across_the_boundary_reads_what_the_rows_say() {
    let mut term = terminal(200, 40_000, true);
    term.resize(ROWS, 60).expect("resize");
    let stale = term.reflow_state().stale_rows;
    assert!(stale > ROWS as u64);
    // The viewport straddles the boundary: stale rows above it, reflowed rows below.
    term.scroll_viewport_to_row(stale - ROWS as u64 / 2);
    let (_, offset, _) = term.scrollbar_state();
    let rows = all_rows(&term);
    let first = (stale - offset) as usize;
    assert!(first > 0 && first < ROWS, "the boundary is not in view");

    let top = term.grid_ref(0, 0).expect("top left");
    let bottom = term.grid_ref(ROWS - 1, 59).expect("bottom right");
    term.set_selection(Some((top, bottom)));
    let copied = term.selection_text().expect("a copy");

    let mut want = Vec::new();
    for y in offset as usize..offset as usize + ROWS {
        want.extend_from_slice(rows.row(y));
        if !rows.wrapped[y] && y + 1 < offset as usize + ROWS {
            want.push(b'\n');
        }
    }
    let trimmed = |s: &[u8]| String::from_utf8_lossy(s).trim_end().to_owned();
    // Stale rows are wider than the pane, and a copy takes the whole row (by design).
    assert_eq!(trimmed(copied.as_bytes()), trimmed(&want));
}

#[test]
fn stale_rows_read_as_clipped_or_padded_cells() {
    for (new_cols, label) in [(40, "clipped"), (100, "padded")] {
        let mut term = Terminal::new(ROWS, 80, 0).expect("terminal");
        let text: String = (0..30_000)
            .map(|n| format!("{n:05} héllo wörld àéîõü {}\r\n", "ñ".repeat(n % 50)))
            .collect();
        term.feed(text.as_bytes());
        term.resize(ROWS, new_cols).expect("resize");
        assert!(term.reflow_state().stale_rows > 0, "{label}: nothing stale");
        term.scroll_viewport_to_row(0);
        assert!(
            term.reflow_state().viewport_stale,
            "{label}: viewport fresh"
        );

        let snap = term.snapshot();
        assert_eq!((snap.rows(), snap.cols()), (ROWS, new_cols), "{label}");
        let mut read = RowText::new();
        term.read_rows(0..ROWS as u64, &mut read).expect("rows");
        let mut map = Vec::new();
        for row in 0..ROWS {
            let cells = snap.screen().row(row);
            let bytes = read.row(row);
            if !snap.row_byte_columns(row, &mut map) {
                map = (0..cells.len() as u16).collect();
            }
            // Each cell's bytes, found by the map, are the bytes the formatter wrote.
            let mut next = 0;
            for (col, cell) in cells.iter().enumerate() {
                let (mut at, mut text) = (next, String::new());
                while map.get(at) == Some(&(col as u16)) {
                    at += 1;
                }
                if cell.has_text() {
                    text.push(cell.c);
                }
                if at > next && at <= bytes.len() && !text.is_empty() {
                    assert_eq!(
                        &bytes[next..at],
                        text.as_bytes(),
                        "{label}: row {row} col {col}"
                    );
                }
                next = at;
            }
            assert!(map.len() <= cells.len() * 4, "{label}: row {row}");
        }
    }
}

#[test]
fn a_word_selection_on_a_padded_stale_row_reads_nothing_past_the_page() {
    // Pages are 30 columns wide; the pane becomes 80. The stale rows are padded.
    let mut term = Terminal::new(ROWS, 30, 0).expect("terminal");
    let text: String = (0..30_000)
        .map(|n| format!("{n:05} {}\r\n", "x".repeat(20)))
        .collect();
    term.feed(text.as_bytes());
    term.resize(ROWS, 80).expect("resize");
    assert!(term.reflow_state().stale_rows > 0);
    term.scroll_viewport_to_row(0);
    let line = term.logical_line_at(3, 5).expect("a line");
    let chars = line.chars();
    assert_eq!(chars.len() % 80, 0, "rows of the pane's width");
    for (i, c) in chars.iter().enumerate() {
        if i % 80 >= 30 {
            assert_eq!(
                *c,
                '\0',
                "cell {} of row {} is past the page",
                i % 80,
                i / 80
            );
        }
    }
    assert!(chars.contains(&'x'));
}

/// 20 000 command lines under OSC 133 marks, then an open prompt the cursor sits on.
fn with_prompts() -> Terminal {
    let mut term = Terminal::new(ROWS, 120, 0).expect("terminal");
    let mut chunk = String::new();
    for n in 0..20_000 {
        chunk.push_str(&format!(
            "\x1b]133;A\x07$ \x1b]133;B\x07cmd {n}\r\n\x1b]133;C\x07out {n} {}\r\n\x1b]133;D;0\x07",
            "o".repeat(n % 90)
        ));
        if chunk.len() > (1 << 19) {
            term.feed(chunk.as_bytes());
            chunk.clear();
        }
    }
    chunk.push_str("\x1b]133;A\x07$ \x1b]133;B\x07typing");
    term.feed(chunk.as_bytes());
    term
}

#[test]
fn prompts_above_the_boundary_survive_a_redraw_clear() {
    let mut term = with_prompts();
    let before = all_rows(&term);
    term.resize(ROWS, 90).expect("resize");
    let stale = term.reflow_state().stale_rows as usize;
    assert!(stale > 1_000, "nothing stale: {stale}");
    let after = all_rows(&term);
    for y in 0..stale {
        assert_eq!(after.row(y), before.row(y), "stale row {y} was touched");
    }
}

/// 10 million short lines resized: the lock hold of one resize stays under the 10 ms gate.
/// Ignored in debug builds (the feed alone takes minutes); run in release.
#[test]
#[ignore = "release-mode measurement"]
fn a_resize_after_a_long_feed_holds_the_lock_briefly() {
    let mut term = Terminal::new(ROWS, 80, 0).expect("terminal");
    let mut chunk = String::new();
    for n in 0..10_000_000u32 {
        chunk.push_str(&format!("{n}\r\n"));
        if chunk.len() > (1 << 20) {
            term.feed(chunk.as_bytes());
            chunk.clear();
        }
    }
    term.feed(chunk.as_bytes());
    let start = Instant::now();
    term.resize(ROWS, 60).expect("resize");
    let held = start.elapsed();
    eprintln!(
        "resize held {held:?}, {} stale rows",
        term.reflow_state().stale_rows
    );
    assert!(term.reflow_state().stale_rows > 0);
    assert!(
        held.as_millis() < 10,
        "the resize held the lock for {held:?}"
    );
}
