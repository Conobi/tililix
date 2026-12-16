//! Memory contract: no allocation while parsing, a constant heap, and a hard bound under hostile input.
#![allow(clippy::arithmetic_side_effects, clippy::indexing_slicing)]

mod support;

use tililix_engine::parser::{Parser, ValidatedLimits, PARSER_MAX_BYTES};

#[global_allocator]
static ALLOC: dhat::Alloc = dhat::Alloc;

fn feed_all(parser: &mut Parser, bytes: &[u8], sink: &mut support::Counting) {
    for chunk in bytes.chunks(16 * 1024) {
        assert_eq!(
            parser.feed(chunk, &ValidatedLimits::DEFAULT, sink),
            chunk.len()
        );
    }
}

fn parsing_allocates_nothing_and_hostile_strings_cannot_grow_the_heap() {
    let corpus = support::mixed_corpus(4 * 1024 * 1024);
    let lines = support::ascii_lines(50_000);
    let mut hostile = Vec::new();
    for prefix in [
        &b"\x1b]0;"[..],
        b"\x1b]8;;",
        b"\x1b]4;",
        b"\x1bP$q",
        b"\x1bP+q",
        b"\x1b]133;",
        b"\x1b]9999;",
        b"\x1b_x",
        b"\x1bX",
    ] {
        for _ in 0..40 {
            hostile.extend_from_slice(prefix);
            hostile.extend(std::iter::repeat_n(b'z', 70_000));
            hostile.extend_from_slice(b"\x1b\\");
        }
    }
    let _profiler = dhat::Profiler::builder().testing().build();
    let mut parser = Parser::new();
    let mut sink = support::Counting::default();
    let constructed = dhat::HeapStats::get();
    assert!(
        constructed.curr_bytes <= PARSER_MAX_BYTES,
        "a fresh parser holds {} bytes",
        constructed.curr_bytes
    );

    feed_all(&mut parser, &corpus, &mut sink);
    let warm = dhat::HeapStats::get();
    for _ in 0..16 {
        feed_all(&mut parser, &corpus, &mut sink);
        feed_all(&mut parser, &lines, &mut sink);
    }
    feed_all(&mut parser, &hostile, &mut sink);
    let after = dhat::HeapStats::get();
    assert_eq!(after.total_blocks, warm.total_blocks, "parsing allocated");
    assert_eq!(after.curr_bytes, warm.curr_bytes);
    assert_eq!(
        after.max_bytes, warm.max_bytes,
        "the heap peak moved while parsing"
    );
    assert!(parser.is_ground());
}

/// Runs the test on the main thread: nothing else in the process allocates while dhat counts.
fn main() {
    parsing_allocates_nothing_and_hostile_strings_cannot_grow_the_heap();
}
