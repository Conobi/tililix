//! Corpora and sinks shared by the parser integration tests.
#![allow(dead_code, clippy::arithmetic_side_effects, clippy::indexing_slicing)]

pub mod perf;

use tililix_engine::parser::{Event, Flow, Sink};

/// Counts events and bytes of text without keeping anything.
#[derive(Default)]
pub struct Counting {
    pub events: u64,
    pub text_events: u64,
    pub data_bytes: u64,
}

impl Sink for Counting {
    fn event(&mut self, event: Event<'_>) -> Flow {
        self.events += 1;
        match event {
            Event::Text(_) => self.text_events += 1,
            Event::Stream(tililix_engine::parser::StreamEvent::Data(d)) => {
                self.data_bytes += d.len() as u64
            }
            _ => {}
        }
        Flow::Continue
    }
}

/// `n` lines of 80 printable ASCII bytes and CRLF.
pub fn ascii_lines(n: usize) -> Vec<u8> {
    let mut out = Vec::with_capacity(n * 82);
    for _ in 0..n {
        out.extend(std::iter::repeat_n(b'x', 80));
        out.extend_from_slice(b"\r\n");
    }
    out
}

/// A repeating mix of SGR, cursor movement, a title, and text: the shape of a build log or a TUI redraw.
pub fn mixed_corpus(len: usize) -> Vec<u8> {
    let unit: &[u8] = b"\x1b[38;2;12;34;56;1mhello \xC3\xA9\xE2\x82\xAC world\x1b[0m\x1b[12;40H\x1b]0;a title\x07\r\n";
    let mut out = Vec::with_capacity(len + unit.len());
    while out.len() < len {
        out.extend_from_slice(unit);
    }
    out
}
