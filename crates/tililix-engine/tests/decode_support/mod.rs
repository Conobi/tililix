//! Helpers for the decoder tests: run bytes through the parser and the decoder, show the results.
#![allow(dead_code, clippy::arithmetic_side_effects, clippy::indexing_slicing)]

pub mod pending_p4;
pub mod pending_p5;

use tililix_engine::parser::{Decoded, Decoder, Event, Flow, Parser, Sink, ValidatedLimits};

/// Decodes every event and keeps the `Debug` text of each result.
#[derive(Default)]
pub struct Shown {
    pub decoder: Decoder,
    pub results: Vec<String>,
}

impl Sink for Shown {
    fn event(&mut self, event: Event<'_>) -> Flow {
        let result = self.decoder.decode_result(event);
        self.results.push(format!("{result:?}"));
        Flow::Continue
    }
}

/// `Debug` text of a decode result, as `Shown` records it.
pub fn is(want: Decoded<'_>) -> String {
    format!("{want:?}")
}

/// Feeds `bytes` in one piece and returns the decoder with the shown results.
pub fn run(bytes: &[u8]) -> Shown {
    let mut parser = Parser::new();
    let mut shown = Shown::default();
    let used = parser.feed(bytes, &ValidatedLimits::DEFAULT, &mut shown);
    assert_eq!(used, bytes.len());
    shown
}

/// The one result of `bytes`; fails if the parser produced zero or several events.
pub fn one(bytes: &[u8]) -> String {
    let shown = run(bytes);
    assert_eq!(shown.results.len(), 1, "{bytes:?}: {:?}", shown.results);
    shown.results.into_iter().next().unwrap_or_default()
}

/// Asserts each `(bytes, want)` pair.
pub fn check(cases: &[(&[u8], Decoded<'_>)]) {
    for (bytes, want) in cases {
        assert_eq!(one(bytes), is(want.clone()), "{bytes:?}");
    }
}
