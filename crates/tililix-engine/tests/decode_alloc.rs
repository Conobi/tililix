//! Memory contract: decoding the common sequences allocates nothing, hostile bytes included.
#![allow(clippy::arithmetic_side_effects, clippy::indexing_slicing)]

mod decode_support;

use decode_support::Shown;
use tililix_engine::parser::{Parser, ValidatedLimits};

#[global_allocator]
static ALLOC: dhat::Alloc = dhat::Alloc;

fn decoding_allocates_nothing_after_warm_up() {
    let mut stream = Vec::new();
    for _ in 0..200 {
        stream.extend_from_slice(b"hello\x1b[1;31m\x1b[2J\x1b[10;5H\x1b[?1049h\x1b[3A\x1b(0\x1b7\x1b8\r\n\x1b[>5u\x1b[6n");
        stream.extend_from_slice(b"\x1b[99999;1;2;3;4;5;6;7;8;9;10;11;12;13;14;15;16;17;18;19;20;21;22;23;24;25;26;27;28;29;30;31;32;33m");
        stream.extend_from_slice(b"\x1b[?\x1b[\x1b[;;;;H\x1b]7;file:///a\x07\x1bP$qm\x1b\\");
    }
    let mut parser = Parser::new();
    let mut shown = Shown::default();
    let _profiler = dhat::Profiler::builder().testing().build();
    parser.feed(&stream, &ValidatedLimits::DEFAULT, &mut shown);
    shown.results.clear();
    // Results are formatted by the test sink; only the decoder's own work is measured below.
    let mut decoder = tililix_engine::parser::Decoder::new();
    struct Quiet<'d>(&'d mut tililix_engine::parser::Decoder);
    impl tililix_engine::parser::Sink for Quiet<'_> {
        fn event(
            &mut self,
            event: tililix_engine::parser::Event<'_>,
        ) -> tililix_engine::parser::Flow {
            let _ = self.0.decode(event);
            tililix_engine::parser::Flow::Continue
        }
    }
    let before = dhat::HeapStats::get();
    for _ in 0..8 {
        parser.feed(&stream, &ValidatedLimits::DEFAULT, &mut Quiet(&mut decoder));
    }
    let after = dhat::HeapStats::get();
    assert_eq!(
        after.total_blocks, before.total_blocks,
        "decoding allocated"
    );
    assert_eq!(
        after.curr_bytes, before.curr_bytes,
        "decoding grew or shrank the live heap"
    );
    assert!(decoder.stats().malformed > 0 || decoder.stats().unknown > 0);
}

/// Runs the test on the main thread: nothing else in the process allocates while dhat counts.
fn main() {
    decoding_allocates_nothing_after_warm_up();
}
