//! Stored scrollback cap against real libghostty-vt: reads leave history
//! compressed, a resize keeps the resident peak bounded, wrap flags read
//! without restoring, and a zero scrollback counts stored bytes.

#![deny(unsafe_code)]

use std::ops::Range;

use tililix_vt::reader::RowText;
use tililix_vt::Terminal;

#[path = "../../tililix-term/tests/perf_common/mod.rs"]
mod perf_common;

const COLS: usize = 80;
const STEP_LIMIT: u32 = 400_000;

/// One numbered line of compressible text.
fn line(n: usize) -> String {
    format!("line {n:07}: the quick brown fox jumps over the lazy dog\r\n")
}

/// Feeds `range` of numbered lines in 1 MiB chunks.
fn feed_lines(term: &mut Terminal, range: Range<usize>) {
    perf_common::feed_chunked(term, range.map(line));
}

/// Steps until COMPLETE; a pass that never ends fails.
fn drain(term: &mut Terminal) {
    perf_common::drain_compression(term, STEP_LIMIT);
}

/// An unlimited-scrollback terminal holding `lines` lines, fully compressed.
fn compressed_history(lines: usize) -> Terminal {
    let mut term = Terminal::new(24, COLS, 0).expect("terminal");
    feed_lines(&mut term, 0..lines);
    drain(&mut term);
    term
}

fn read_all(term: &Terminal, out: &mut Vec<(String, bool)>) {
    let total = term.total_rows();
    let mut rows = RowText::new();
    let mut y = 0;
    while y < total {
        let end = (y + 4_096).min(total);
        term.read_rows(y..end, &mut rows).expect("rows in range");
        for i in 0..rows.rows() {
            out.push((
                String::from_utf8_lossy(rows.row(i)).into_owned(),
                rows.wrapped[i],
            ));
        }
        y = end;
    }
}

#[test]
fn a_whole_history_read_leaves_every_page_compressed() {
    let term = compressed_history(60_000);
    let before = term.memory_usage();
    assert!(
        before.compressed_pages > 20,
        "only {} pages compressed",
        before.compressed_pages
    );

    let mut rows = Vec::new();
    read_all(&term, &mut rows);

    let after = term.memory_usage();
    assert_eq!(
        after.compressed_pages, before.compressed_pages,
        "a read restored pages"
    );
    assert_eq!(after.resident_bytes, before.resident_bytes);
    assert_eq!(rows.len() as u64, term.total_rows());
}

#[test]
fn wrap_flags_read_from_compressed_history_match_the_resident_read() {
    // Long lines wrap; some rows end in spaces. Two identical terminals: one resident.
    let build = |compress: bool| {
        let mut t = Terminal::new(24, COLS, 0).expect("terminal");
        for n in 0..20_000 {
            let tail = if n % 7 == 0 { "   " } else { "" };
            let text = format!("{n:06} {}{tail}\r\n", "w".repeat(10 + (n * 37) % 200));
            t.feed(text.as_bytes());
        }
        if compress {
            drain(&mut t);
        }
        t
    };
    let resident = build(false);
    let packed = build(true);
    let compressed = packed.memory_usage().compressed_pages;
    assert!(compressed > 5);

    let (mut want, mut got) = (Vec::new(), Vec::new());
    read_all(&resident, &mut want);
    read_all(&packed, &mut got);

    assert_eq!(
        got, want,
        "text or wrap flags differ between a compressed and a resident read"
    );
    assert_eq!(
        packed.memory_usage().compressed_pages,
        compressed,
        "the read restored pages"
    );
    assert!(
        want.iter().any(|(_, w)| *w),
        "the fixture has no wrapped rows"
    );
}

#[test]
fn a_resize_over_compressed_history_keeps_the_peak_bounded_and_the_rows_identical() {
    let mut packed = compressed_history(80_000);
    let mut plain = Terminal::new(24, COLS, 0).expect("terminal");
    feed_lines(&mut plain, 0..80_000);
    let before = packed.memory_usage();

    packed.resize(24, 100).expect("resize");
    plain.resize(24, 100).expect("resize");

    let after = packed.memory_usage();
    let resident_before = before.pages - before.compressed_pages;
    let resident_after = after.pages - after.compressed_pages;
    assert!(
        resident_after <= resident_before + 8,
        "resident pages went from {resident_before} to {resident_after}"
    );
    assert!(after.compressed_pages > 0);
    let (mut a, mut b) = (Vec::new(), Vec::new());
    read_all(&packed, &mut a);
    read_all(&plain, &mut b);
    assert_eq!(a, b, "a compressed history reflowed to different rows");
}

#[test]
fn a_zero_scrollback_counts_stored_bytes_and_compresses_while_it_grows() {
    let mut term = Terminal::new(24, COLS, 0).expect("terminal");
    feed_lines(&mut term, 0..200_000);
    let usage = term.memory_usage();
    assert!(usage.stored_bytes > 0);
    assert!(
        usage.stored_bytes <= usage.resident_bytes + 1,
        "stored bytes exceed resident bytes"
    );
    // Encode-on-grow ran without any idle pass.
    assert!(
        usage.compressed_pages > 0,
        "no page was compressed during the feed"
    );

    // A finite scrollback keeps the logical cap: nothing is compressed by growth alone.
    let mut finite = Terminal::new(24, COLS, 50_000).expect("terminal");
    feed_lines(&mut finite, 0..120_000);
    assert_eq!(finite.memory_usage().compressed_pages, 0);
}
