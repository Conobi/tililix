//! Coverage-guided fuzz target for the parser: no panic and chunk independence of the counters.

use tililix_engine::parser::{Event, Flow, ParserN, Sink, ValidatedLimits};

struct Count(usize);

impl Sink for Count {
    fn event(&mut self, _event: Event<'_>) -> Flow {
        self.0 += 1;
        Flow::Continue
    }
}

fn run(bytes: &[u8], cuts: &[usize]) -> (usize, tililix_engine::parser::ParserStats) {
    let mut parser = ParserN::<32>::new();
    let mut sink = Count(0);
    let mut at = 0;
    for &cut in cuts {
        let end = at.max(cut.min(bytes.len()));
        parser.feed(&bytes[at..end], &ValidatedLimits::DEFAULT, &mut sink);
        at = end;
    }
    parser.feed(&bytes[at..], &ValidatedLimits::DEFAULT, &mut sink);
    (sink.0, (*parser.stats()).chunk_invariant())
}

#[test]
fn the_parser_never_panics_and_its_counters_are_chunk_independent() {
    bolero::check!()
        .with_type::<(Vec<u8>, Vec<u8>)>()
        .for_each(|(bytes, cuts)| {
            let mut cuts: Vec<usize> = cuts.iter().map(|c| usize::from(*c) * 8).collect();
            cuts.sort_unstable();
            let (_, whole_stats) = run(bytes, &[]);
            let (_, split_stats) = run(bytes, &cuts);
            assert_eq!(whole_stats, split_stats);
        });
}
