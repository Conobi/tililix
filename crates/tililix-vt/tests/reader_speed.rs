//! Reader cost in CPU time (ignored; run with `--release --ignored --nocapture`).
//! Records the numbers the search's turn budget and the draw's anchor read
//! rely on; asserts the draw-side bound and that a worker turn at the newest
//! end of a 500k-row history can still read a useful slice.

use std::time::Duration;

use tililix_vt::reader::{AnchorMark, RowText};
use tililix_vt::Terminal;

/// On-CPU time of the calling thread, from `/proc/thread-self/schedstat`.
fn thread_cpu() -> Duration {
    let stat = std::fs::read_to_string("/proc/thread-self/schedstat").expect("schedstat");
    let ns: u64 = stat
        .split_whitespace()
        .next()
        .and_then(|field| field.parse().ok())
        .expect("schedstat on-CPU nanoseconds");
    Duration::from_nanos(ns)
}

/// A 40×120 terminal holding `lines` mixed lines of history.
fn filled(lines: usize) -> Terminal {
    let mut t = Terminal::new(40, 120, lines + 1000).expect("terminal");
    let mut chunk = Vec::with_capacity(64 * 1024);
    for i in 0..lines {
        let line = if i % 7 == 0 {
            format!("{i} {}\r\n", "x".repeat(130))
        } else {
            format!("{i} compiling crate number {i} with some words\r\n")
        };
        chunk.extend_from_slice(line.as_bytes());
        if chunk.len() > 60 * 1024 {
            t.feed(&chunk);
            chunk.clear();
        }
    }
    t.feed(&chunk);
    t
}

#[test]
#[ignore = "measurement: cargo test --release -p tililix-vt --test reader_speed -- --ignored --nocapture"]
fn read_cost_per_row_and_per_wrap_flag() {
    let t = filled(100_000);
    let history = t.scrollback_rows();
    let mut out = RowText::new();
    let slice = 96 * 1024 / 120;
    let start = thread_cpu();
    let mut rows = 0u64;
    let mut wrapped = 0usize;
    let mut y = 0;
    while y < history {
        let end = (y + slice).min(history);
        t.read_rows(y..end, &mut out).expect("read");
        wrapped += out.wrapped.iter().filter(|&&w| w).count();
        rows += end - y;
        y = end;
    }
    let took = thread_cpu() - start;
    println!(
        "100k lines: read {rows} rows ({wrapped} wrapped) in {took:?} CPU: {:.2} µs/row, slice of {slice} rows ≈ {:?}",
        took.as_secs_f64() * 1e6 / rows as f64,
        took / u32::try_from(rows.div_ceil(slice)).unwrap_or(u32::MAX)
    );
    // A short history, where a `WRAP` lookup is cheap and the flags are
    // read per row: the newest slice, read until 100 ms of CPU went by.
    let small = filled(2_000);
    let history = small.scrollback_rows();
    let (from, mut reads) = (history - slice, 0u32);
    let start = thread_cpu();
    while thread_cpu() - start < Duration::from_millis(100) {
        small.read_rows(from..history, &mut out).expect("read");
        reads += 1;
    }
    let each = (thread_cpu() - start) / reads;
    println!(
        "2k lines: slice of {slice} rows ≈ {each:?}, {:?}/row",
        each / u32::try_from(slice).unwrap_or(u32::MAX)
    );
}

/// A `rows`×`cols` terminal fed `text` in 60 KiB pieces, `history` rows of
/// scrollback kept.
fn fed(rows: usize, cols: usize, history: usize, text: &[u8]) -> Terminal {
    let mut t = Terminal::new(rows, cols, history + 1000).expect("terminal");
    for piece in text.chunks(60 * 1024) {
        t.feed(piece);
    }
    t
}

/// CPU time per row of reading `window` history rows at the newest end, in
/// slices of `slice` rows, newest first (as a worker's update and first fill
/// turns do). A SCREEN grid ref walks the page list, so per-row `WRAP` reads
/// would make the newest rows of a long history the dearest; there the
/// reader takes the flags from a second, unwrapped format instead.
fn newest_end_cost(t: &Terminal, slice: u64, window: u64) -> Duration {
    let history = t.scrollback_rows();
    let lowest = history.saturating_sub(window);
    let mut out = RowText::new();
    let start = thread_cpu();
    let mut y = history;
    while y > lowest {
        let from = y.saturating_sub(slice).max(lowest);
        t.read_rows(from..y, &mut out).expect("read");
        y = from;
    }
    (thread_cpu() - start) / u32::try_from(history - lowest).unwrap_or(u32::MAX).max(1)
}

/// The read cost per row at the newest end of 500k-row histories, and how
/// many rows a 1 ms turn reads there:
/// - 500k rows at 120 columns, every row full (lines of 50 rows, so 49 of
///   50 rows soft-wrapped), against 500k rows of 118 bytes, none wrapped:
///   the difference per row is what wrapped rows add;
/// - one logical line of 500k rows at 20 columns (every row wrapped).
#[test]
#[ignore = "measurement: cargo test --release -p tililix-vt --test reader_speed -- --ignored --nocapture"]
fn wrap_cost_on_500k_wrapped_rows() {
    let rows = 500_000usize;
    let window = 20_000u64;
    let slice = 96 * 1024 / 120;
    let short = [&b"x".repeat(118)[..], &b"\r\n"[..]].concat().repeat(rows);
    let plain = newest_end_cost(&fed(40, 120, rows, &short), slice, window);
    drop(short);
    let wrapped_text = [&b"y".repeat(120 * 50)[..], &b"\r\n"[..]]
        .concat()
        .repeat(rows / 50);
    let wrapped = newest_end_cost(&fed(40, 120, rows, &wrapped_text), slice, window);
    drop(wrapped_text);
    let one_line = fed(24, 20, rows, &b"b".repeat(20 * rows));
    let narrow = newest_end_cost(&one_line, 96 * 1024 / 20, window);
    let per_ms = |each: Duration| 1e6 / (each.as_nanos().max(1) as f64);
    println!(
        "500k rows, newest {window}: 118-byte rows {plain:?}/row; full soft-wrapped rows at 120 cols {wrapped:?}/row \
         (wrapped rows add ≈ {:?}/row), {:.0} rows per 1 ms turn; one 500k-row line at 20 cols {narrow:?}/row, {:.0} rows per 1 ms turn",
        wrapped.saturating_sub(plain),
        per_ms(wrapped),
        per_ms(narrow),
    );
    assert!(
        per_ms(wrapped) >= 256.0 && per_ms(narrow) >= 256.0,
        "BLOCKED: a 1 ms turn reads fewer than 256 rows at the newest end of 500k wrapped rows \
         ({:.0} at 120 cols, {:.0} at 20 cols)",
        per_ms(wrapped),
        per_ms(narrow),
    );
}

#[test]
#[ignore = "measurement: cargo test --release -p tililix-vt --test reader_speed -- --ignored --nocapture"]
fn row_anchor_read_cost_at_100k_and_500k_lines() {
    for lines in [100_000, 500_000] {
        let mut t = filled(lines);
        let newest = t.scrollback_rows() - 1;
        t.set_row_anchor(
            newest,
            AnchorMark {
                abs: newest,
                epoch: 1,
            },
        )
        .expect("anchor");
        let reads = 10_000u32;
        let start = thread_cpu();
        for _ in 0..reads {
            assert!(t.row_anchor().is_some());
        }
        let each = (thread_cpu() - start) / reads;
        println!("{lines} lines: row_anchor() {each:?} CPU each");
        assert!(
            each <= Duration::from_micros(10),
            "the draw's anchor read stays ≤ 10 µs: {each:?}"
        );
    }
}
