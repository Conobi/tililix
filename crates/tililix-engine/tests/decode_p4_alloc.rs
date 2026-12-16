//! Memory contract: SGR iteration, XTGETTCAP name iteration and the window decoders allocate nothing.
#![allow(clippy::arithmetic_side_effects, clippy::indexing_slicing)]

use tililix_engine::parser::{Action, Decoder, Event, Flow, Parser, Query, Sink, ValidatedLimits};

#[global_allocator]
static ALLOC: dhat::Alloc = dhat::Alloc;

/// Decodes every event and walks what the decoders hand out, counting the items it saw.
struct Walk<'d> {
    decoder: &'d mut Decoder,
    seen: u64,
}

impl Sink for Walk<'_> {
    fn event(&mut self, event: Event<'_>) -> Flow {
        match self.decoder.decode(event) {
            Some(Action::Sgr(params)) => {
                self.seen += params.iter().take(1_000).count() as u64;
            }
            Some(Action::Query(Query::XtGetTcap(names))) => {
                self.seen += names
                    .iter()
                    .take(10_000)
                    .filter(|e| e.name().is_some())
                    .count() as u64;
            }
            Some(Action::Window(_) | Action::Query(_)) => self.seen += 1,
            _ => {}
        }
        Flow::Continue
    }
}

fn p4_decoding_allocates_nothing_after_warm_up() {
    let mut stream = Vec::new();
    for _ in 0..100 {
        stream.extend_from_slice(
            b"\x1b[1;31m\x1b[38;5;196m\x1b[38;2;1;2;3;48;2;4;5;6m\x1b[4:3;58:2::7:8:9m\x1b[0m",
        );
        stream.extend_from_slice(b"\x1b[1;2;3;4;5;6;7;8;9;21;22;23;24;25;27;28;29;30;31;32;33;34;35;36;37;39;40;41;42;43;44;45m");
        stream.extend_from_slice(b"\x1b[38;5\x1b[38:2:1:2m\x1b[58:4:m\x1b[99;300m");
        stream.extend_from_slice(b"\x1bP$qm\x1b\\\x1bP$q q\x1b\\\x1bP$qzzz\x1b\\");
        stream.extend_from_slice(b"\x1bP+q544e;536D756C78;zz;;5\x1b\\\x1bP+q;;;;;;;;\x1b\\");
        stream.extend_from_slice(b"\x1b[22;0t\x1b[23;2t\x1b[18t\x1b[8;24;80t\x1b[21t\x1b[13t");
    }
    let mut parser = Parser::new();
    let mut decoder = Decoder::new();
    let _profiler = dhat::Profiler::builder().testing().build();
    // Warm-up: the parser's own buffers and the decoder's first use.
    let mut warm = Walk {
        decoder: &mut decoder,
        seen: 0,
    };
    parser.feed(&stream, &ValidatedLimits::DEFAULT, &mut warm);
    assert!(
        warm.seen > 1_000,
        "the stream decoded nothing: {}",
        warm.seen
    );

    // The libtest harness thread allocates now and then: the minimum over several windows is the
    // decoder's own count.
    let mut least = u64::MAX;
    for _ in 0..5 {
        let before = dhat::HeapStats::get();
        let mut walk = Walk {
            decoder: &mut decoder,
            seen: 0,
        };
        parser.feed(&stream, &ValidatedLimits::DEFAULT, &mut walk);
        let after = dhat::HeapStats::get();
        assert!(walk.seen > 1_000);
        least = least.min(after.total_blocks - before.total_blocks);
    }
    assert_eq!(least, 0, "the decoders allocated");
    assert!(decoder.stats().malformed > 0 && decoder.stats().parsed_ignored > 0);
}

/// Runs the test on the main thread: nothing else in the process allocates while dhat counts.
fn main() {
    p4_decoding_allocates_nothing_after_warm_up();
}
