//! OSC 1337: only `Copy=:<base64>` is handled; every other subcommand is skipped.

use super::decode::{B64Sink, Fed};
use super::limits::OSC52_RAW_MAX;
use super::location::ClipboardLocation;
use super::osc52::finish_write;
use super::policy::ClipboardPolicy;
use super::streams::ClipboardCx;
use super::write::ClipboardWrite;
use crate::parser::Flow;

const COPY_PREFIX: &[u8] = b"Copy=:";

/// One OSC 1337 string in flight: the prefix check, then the OSC 52 write path.
pub(crate) struct Osc1337 {
    matched: usize,
    sink: Option<B64Sink>,
}

impl Osc1337 {
    pub(crate) fn new() -> Osc1337 {
        Osc1337 {
            matched: 0,
            sink: None,
        }
    }

    /// One slice of the string; `AbortStream` at the first byte that is not `Copy=:`, at the
    /// first payload byte of a denied write, and on bad or oversized base64.
    pub(crate) fn data(&mut self, bytes: &[u8], policy: &ClipboardPolicy) -> Flow {
        let mut rest = bytes;
        while self.matched < COPY_PREFIX.len() {
            let Some((&byte, tail)) = rest.split_first() else {
                return Flow::Continue;
            };
            if COPY_PREFIX.get(self.matched) != Some(&byte) {
                return Flow::AbortStream;
            }
            self.matched = self.matched.saturating_add(1);
            rest = tail;
        }
        if rest.is_empty() {
            return Flow::Continue;
        }
        if self.sink.is_none() {
            if !policy.write {
                return Flow::AbortStream;
            }
            self.sink = Some(B64Sink::new(OSC52_RAW_MAX));
        }
        match self.sink.as_mut().map(|sink| sink.feed(rest)) {
            Some(Fed::Invalid | Fed::TooBig) => Flow::AbortStream,
            Some(Fed::Ok) | None => Flow::Continue,
        }
    }

    /// The string ended with a real terminator.
    pub(crate) fn end(self, cx: &mut ClipboardCx<'_>) {
        if self.matched < COPY_PREFIX.len() {
            return;
        }
        match self.sink {
            Some(sink) => finish_write(ClipboardLocation::Standard, sink, cx),
            None if cx.policy.write => cx.host.write(ClipboardWrite {
                location: ClipboardLocation::Standard,
                text: None,
            }),
            None => {}
        }
    }
}
