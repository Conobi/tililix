//! Idle scrollback compression against real libghostty-vt: what a pass does to
//! memory, that every row reads back identical, and when the activity token moves.

#![deny(unsafe_code)]

use std::ops::Range;

use tililix_vt::reader::RowText;
use tililix_vt::Terminal;

#[path = "../../tililix-term/tests/perf_common/mod.rs"]
mod perf_common;

const COLS: usize = 80;
/// A pass over this test's history takes a few hundred steps; past this it never ends.
const STEP_LIMIT: u32 = 200_000;

/// One numbered line of compressible text.
fn line(n: usize) -> String {
    format!("line {n:07}: the quick brown fox jumps over the lazy dog\r\n")
}

/// Feeds `range` of numbered lines in 1 MiB chunks.
fn feed_lines(term: &mut Terminal, range: Range<usize>) {
    perf_common::feed_chunked(term, range.map(line));
}

/// A terminal with unlimited history (the 1 GiB logical cap) holding `lines` lines.
fn history(lines: usize) -> Terminal {
    let mut term = Terminal::new(24, COLS, 0).expect("terminal");
    feed_lines(&mut term, 0..lines);
    term
}

/// Steps until COMPLETE, and how many it took; a pass that never ends fails.
fn drain(term: &mut Terminal) -> u32 {
    perf_common::drain_compression(term, STEP_LIMIT)
}

/// The text of SCREEN rows `range`.
fn rows(term: &Terminal, range: Range<u64>) -> RowText {
    let mut out = RowText::new();
    term.read_rows(range, &mut out).expect("rows in range");
    out
}

#[test]
fn this_target_can_reclaim_memory() {
    let term = Terminal::new(24, COLS, 0).expect("terminal");
    assert!(term.memory_usage().supported);
}

#[test]
fn a_pass_compresses_cold_history_and_every_row_reads_back_identical() {
    let mut term = history(40_000);
    let scrollback = term.scrollback_rows();
    assert!(scrollback > 30_000, "only {scrollback} history rows");
    let before = term.memory_usage();
    let text_before = rows(&term, 0..scrollback);
    assert_eq!(before.compressed_pages, 0);

    drain(&mut term);
    let after = term.memory_usage();
    assert!(after.compressed_pages > 0, "nothing was compressed");
    assert!(
        after.resident_bytes * 2 < before.resident_bytes,
        "resident {} B did not fall below half of {} B",
        after.resident_bytes,
        before.resident_bytes
    );
    assert!(after.compressed_bytes <= after.resident_bytes);
    // Compression changes the representation only.
    assert_eq!(after.pages, before.pages);
    // Virtual bytes include the page pool's unused items, and a compressed page gives
    // its item back to the pool: the figure never shrinks, and grows by at most the
    // pool's retained items (4: upstream's page preheat). Every page here is a standard
    // one and the pool starts empty, so one pool item is `virtual_bytes / pages`.
    let item = before.virtual_bytes / before.pages;
    assert!(after.virtual_bytes >= before.virtual_bytes);
    assert!(
        after.virtual_bytes <= before.virtual_bytes + 4 * item,
        "virtual bytes grew from {} to {} ({item} B per pool item)",
        before.virtual_bytes,
        after.virtual_bytes
    );
    assert_eq!(term.scrollback_rows(), scrollback);
    // The visible window and the page holding the active rows stay resident.
    assert!(after.compressed_pages < after.pages);

    assert_eq!(rows(&term, 0..scrollback), text_before);
}

#[test]
fn a_read_leaves_pages_compressed_and_does_not_move_the_token() {
    let mut term = history(40_000);
    drain(&mut term);
    let token = term.compression_token();
    let compressed = term.memory_usage();

    let _ = rows(&term, 0..4_000);
    let read = term.memory_usage();
    assert_eq!(
        read.resident_bytes, compressed.resident_bytes,
        "a read restored pages"
    );
    assert_eq!(read.compressed_pages, compressed.compressed_pages);
    assert_eq!(term.compression_token(), token, "a read moved the token");

    drain(&mut term);
    assert_eq!(
        term.memory_usage().resident_bytes,
        compressed.resident_bytes
    );
    assert_eq!(term.compression_token(), token, "a step moved the token");
}

#[test]
fn output_scroll_and_resize_move_the_token_but_steps_and_reads_do_not() {
    let mut term = history(5_000);
    let t0 = term.compression_token();
    let _ = rows(&term, 0..100);
    let _ = term.memory_usage();
    drain(&mut term);
    assert_eq!(
        term.compression_token(),
        t0,
        "reads or steps moved the token"
    );

    feed_lines(&mut term, 5_000..5_400);
    let t1 = term.compression_token();
    assert_ne!(t1, t0, "output that grows history left the token alone");

    term.scroll_viewport_delta(-10);
    let t2 = term.compression_token();
    assert_ne!(t2, t1, "a viewport scroll left the token alone");

    term.resize(24, 100).expect("resize");
    let t3 = term.compression_token();
    assert_ne!(t3, t2, "a resize left the token alone");
}

#[test]
fn compression_never_changes_how_much_history_the_limit_keeps() {
    // The limit counts uncompressed size, so a compressing and a plain
    // terminal prune identically. 2000 lines plus the page margin.
    let mut plain = Terminal::new(24, COLS, 2_000).expect("terminal");
    let mut packed = Terminal::new(24, COLS, 2_000).expect("terminal");
    for start in (0..20_000).step_by(2_000) {
        feed_lines(&mut plain, start..start + 2_000);
        feed_lines(&mut packed, start..start + 2_000);
        drain(&mut packed);
    }
    assert_eq!(packed.scrollback_rows(), plain.scrollback_rows());
    // Checked before the reads below, which restore the pages they touch.
    assert!(packed.memory_usage().compressed_pages > 0);
    let total = plain.total_rows();
    assert_eq!(rows(&packed, 0..total), rows(&plain, 0..total));
}

#[test]
fn erasing_scrollback_and_a_reset_leave_a_readable_terminal() {
    let mut term = history(20_000);
    drain(&mut term);
    assert!(term.memory_usage().compressed_pages > 0);

    term.feed(b"\x1b[3J");
    assert_eq!(term.scrollback_rows(), 0, "ED 3 left history behind");
    drain(&mut term);
    let total = term.total_rows();
    let _ = rows(&term, 0..total);

    feed_lines(&mut term, 0..8_000);
    drain(&mut term);
    term.reset();
    assert_eq!(term.total_rows(), 24);
    assert!(drain(&mut term) <= 2, "an emptied terminal needs no pass");
    assert_eq!(term.memory_usage().compressed_pages, 0);
}

/// Pages that stay resident after a pass: those not compressed.
fn resident_pages(term: &Terminal) -> u64 {
    let usage = term.memory_usage();
    usage.pages - usage.compressed_pages
}

#[test]
fn the_viewport_page_stays_resident_in_addition_to_the_active_page() {
    // Two identical terminals; one views the bottom (the active page is the viewport),
    // the other the top. Scrolling alone decompresses nothing, so scroll before the pass.
    let mut bottom = history(40_000);
    let mut top = history(40_000);
    top.scroll_viewport_to_row(0);
    drain(&mut bottom);
    drain(&mut top);
    let (at_bottom, at_top) = (resident_pages(&bottom), resident_pages(&top));
    assert!(at_bottom >= 1, "the active page was compressed");
    assert_eq!(
        at_top,
        at_bottom + 1,
        "viewport at the top keeps exactly its own page resident on top of the active page \
         (bottom {at_bottom}, top {at_top}; a viewport spanning two pages would make it +2: report the numbers)"
    );
}

#[test]
fn a_terminal_without_history_has_nothing_to_compress() {
    // A byte cap of 0 keeps no history, so the pass is two inspect-only steps and no
    // page is ever compressed; if history exists here the cap is wrong, not compression.
    let mut term = Terminal::without_scrollback(24, COLS).expect("terminal");
    feed_lines(&mut term, 0..2_000);
    assert_eq!(
        term.scrollback_rows(),
        0,
        "this terminal must keep no history"
    );
    assert!(drain(&mut term) <= 2);
    assert_eq!(term.memory_usage().compressed_pages, 0);
}
