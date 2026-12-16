//! Memory contract: decoding OSC allocates nothing, except the lossy copy of an invalid-UTF-8 notification.
#![allow(clippy::arithmetic_side_effects, clippy::indexing_slicing)]

use tililix_engine::parser::{
    Action, ColourOp, Decoder, Event, Flow, Parser, Sink, ValidatedLimits,
};

#[global_allocator]
static ALLOC: dhat::Alloc = dhat::Alloc;

const CLEAN: &[u8] = b"\x1b]0;title\x07\x1b]2;a longer title here\x1b\\\x1b]7;file:///srv/app/dir\x07\
\x1b]8;id=1;https://example.test/x\x07\x1b]8;;\x07\x1b]9;build finished\x07\x1b]9;4;1;42\x07\
\x1b]777;notify;T;B\x07\x1b]133;A;aid=1;k=s\x07\x1b]133;D;0\x07\x1b]4;1;?;2;rgb:ff/00/00;3;DarkSlateGray\x07\
\x1b]10;?;#fff\x07\x1b]104;1;2\x07\x1b]104\x07\x1b]110\x07\x1b]9;1;5\x07\x1b]9;4;9\x07\x1b]9;12\x07\x1b]9;9;/p\x07";

const LOSSY: &[u8] = b"\x1b]9;\xff\xfe broken\x07\x1b]777;notify;\xff;\xfe\x07";

struct Quiet<'d> {
    decoder: &'d mut Decoder,
    items: u64,
}

impl Sink for Quiet<'_> {
    fn event(&mut self, event: Event<'_>) -> Flow {
        if let Some(Action::Colour(op)) = self.decoder.decode(event) {
            let n = match op {
                ColourOp::Palette(i) => i.iter().count(),
                ColourOp::PaletteReset(i) => i.iter().count(),
                ColourOp::Dynamic(i) => i.iter().count(),
                ColourOp::DynamicReset(_) => 1,
            };
            self.items += n as u64;
        }
        Flow::Continue
    }
}

/// Heap blocks allocated while feeding `stream` fifty times, and the colour items iterated.
fn blocks(parser: &mut Parser, decoder: &mut Decoder, stream: &[u8]) -> (u64, u64) {
    let mut sink = Quiet { decoder, items: 0 };
    let before = dhat::HeapStats::get();
    for _ in 0..50 {
        parser.feed(stream, &ValidatedLimits::DEFAULT, &mut sink);
    }
    let after = dhat::HeapStats::get();
    (after.total_blocks - before.total_blocks, sink.items)
}

fn decoding_allocates_nothing_after_warm_up() {
    let _profiler = dhat::Profiler::builder().testing().build();
    let mut parser = Parser::new();
    let mut decoder = Decoder::new();
    blocks(&mut parser, &mut decoder, CLEAN); // warm up
                                              // The libtest thread allocates too: take the minimum over several windows.
    let windows: Vec<(u64, u64)> = (0..5)
        .map(|_| blocks(&mut parser, &mut decoder, CLEAN))
        .collect();
    let min = windows.iter().map(|w| w.0).min().unwrap();
    assert_eq!(min, 0, "clean OSC decoding allocated: {windows:?}");
    assert!(
        windows.iter().all(|w| w.1 > 0),
        "the colour iterators never ran"
    );
    assert!(
        decoder.stats().malformed > 0,
        "the malformed forms never ran"
    );
    // Control: the lossy copies do allocate, so a zero above cannot be a broken counter.
    let lossy: u64 = (0..5)
        .map(|_| blocks(&mut parser, &mut decoder, LOSSY).0)
        .sum();
    assert!(lossy >= 200, "the control did not allocate: {lossy}");
}

/// Runs the test on the main thread: nothing else in the process allocates while dhat counts.
fn main() {
    decoding_allocates_nothing_after_warm_up();
}
