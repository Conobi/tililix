//! OSC 52 (`52;Pc;Pd`). The parser's `Data` starts after `52;`, so the machine sees `Pc;Pd`.

use super::decode::{B64Sink, Fed};
use super::limits::{OSC52_HEADER_MAX, OSC52_RAW_MAX};
use super::location::ClipboardLocation;
use super::policy::{ClipboardPolicy, ReadPolicy};
use super::streams::ClipboardCx;
use super::write::ClipboardWrite;
use crate::parser::{Flow, Terminator};

enum Phase {
    /// Collecting `Pc`, up to the first `;`.
    Header,
    /// The header is read; no payload byte yet.
    Pending(ClipboardLocation),
    /// The payload so far is one `?`: a read.
    Read(ClipboardLocation),
    /// The payload is base64 text for a write.
    Write(ClipboardLocation, B64Sink),
}

/// One OSC 52 string in flight. Nothing is applied before [`end`](Self::end).
pub(crate) struct Osc52 {
    header: [u8; OSC52_HEADER_MAX],
    len: usize,
    phase: Phase,
}

impl Osc52 {
    pub(crate) fn new() -> Osc52 {
        Osc52 {
            header: [0; OSC52_HEADER_MAX],
            len: 0,
            phase: Phase::Header,
        }
    }

    /// One slice of the string. `AbortStream` skips the rest: a header over 16 bytes, a denied
    /// write at its first payload byte, bad base64, a payload over the cap, or a `?` followed
    /// by anything.
    pub(crate) fn data(&mut self, bytes: &[u8], policy: &ClipboardPolicy) -> Flow {
        let mut rest = bytes;
        loop {
            match &mut self.phase {
                Phase::Header => {
                    let split = rest.iter().position(|&b| b == b';');
                    let head = match split {
                        Some(i) => rest.get(..i).unwrap_or_default(),
                        None => rest,
                    };
                    let end = self.len.saturating_add(head.len());
                    let Some(slot) = self.header.get_mut(self.len..end) else {
                        return Flow::AbortStream;
                    };
                    slot.copy_from_slice(head);
                    self.len = end;
                    let Some(i) = split else {
                        return Flow::Continue;
                    };
                    rest = rest.get(i.saturating_add(1)..).unwrap_or_default();
                    let location = match self.header.first() {
                        Some(&letter) if self.len > 0 => ClipboardLocation::from_letter(letter),
                        _ => ClipboardLocation::Standard,
                    };
                    self.phase = Phase::Pending(location);
                }
                Phase::Pending(location) => {
                    let location = *location;
                    let Some(&first) = rest.first() else {
                        return Flow::Continue;
                    };
                    if first == b'?' {
                        rest = rest.get(1..).unwrap_or_default();
                        self.phase = Phase::Read(location);
                    } else if policy.write {
                        self.phase = Phase::Write(location, B64Sink::new(OSC52_RAW_MAX));
                    } else {
                        return Flow::AbortStream;
                    }
                }
                Phase::Read(_) => {
                    return if rest.is_empty() {
                        Flow::Continue
                    } else {
                        Flow::AbortStream
                    };
                }
                Phase::Write(_, sink) => {
                    return match sink.feed(rest) {
                        Fed::Ok => Flow::Continue,
                        Fed::Invalid | Fed::TooBig => Flow::AbortStream,
                    };
                }
            }
        }
    }

    /// The string ended with a real terminator: raise the effect or the read.
    pub(crate) fn end(self, terminator: Terminator, cx: &mut ClipboardCx<'_>) {
        match self.phase {
            Phase::Header => {}
            Phase::Pending(location) => {
                if cx.policy.write {
                    cx.host.write(ClipboardWrite {
                        location,
                        text: None,
                    });
                }
            }
            Phase::Read(location) => {
                let ask = cx.policy.read == ReadPolicy::Ask;
                let _ = cx.host.read(location, terminator, ask);
            }
            Phase::Write(location, sink) => finish_write(location, sink, cx),
        }
    }
}

/// Raises the write of a finished payload; nothing happens when the base64 is incomplete, the
/// bytes are not UTF-8, or the host turned writes off since the first payload byte.
pub(crate) fn finish_write(location: ClipboardLocation, sink: B64Sink, cx: &mut ClipboardCx<'_>) {
    if !cx.policy.write {
        return;
    }
    if let Some(text) = sink.finish().and_then(|raw| String::from_utf8(raw).ok()) {
        cx.host.write(ClipboardWrite {
            location,
            text: Some(text),
        });
    }
}
