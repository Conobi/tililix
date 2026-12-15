//! Base64 payloads decoded into a `Vec` under a hard cap, in bounded steps.

use super::limits::FEED_STEP;
use crate::graphics::base64::B64Stream;

/// Smallest first allocation of a growing payload.
const MIN_GROW: usize = 65_536;

/// Result of one capped feed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Fed {
    /// All input decoded and the output is within the cap.
    Ok,
    /// A byte outside the strict alphabet, or padding in the wrong place.
    Invalid,
    /// The output passed the cap (by at most one step).
    TooBig,
}

/// Makes room for `extra` more bytes in `out`, growing by a quarter instead of doubling and
/// never past `cap` plus one step, so a payload never holds twice what it may hold.
pub(crate) fn reserve_capped(out: &mut Vec<u8>, extra: usize, cap: usize) {
    let need = out.len().saturating_add(extra);
    if need <= out.capacity() {
        return;
    }
    let grown = out
        .capacity()
        .saturating_add(out.capacity() / 4)
        .max(need)
        .max(MIN_GROW);
    let target = grown.min(cap.saturating_add(FEED_STEP)).max(need);
    out.reserve_exact(target.saturating_sub(out.len()));
}

/// Decodes `data` onto `out` in steps of [`FEED_STEP`] input bytes, so `out` passes `cap` by at
/// most one step before the call reports it. Bytes decoded before an error stay in `out`; the
/// caller discards both on `Invalid` and `TooBig`.
pub(crate) fn feed_capped(
    stream: &mut B64Stream,
    data: &[u8],
    out: &mut Vec<u8>,
    cap: usize,
) -> Fed {
    for part in data.chunks(FEED_STEP) {
        reserve_capped(out, B64Stream::max_decoded(part.len()), cap);
        if stream.feed(part, out).is_err() {
            return Fed::Invalid;
        }
        if out.len() > cap {
            return Fed::TooBig;
        }
    }
    Fed::Ok
}

/// A base64 payload decoded as it arrives, with a cap on the decoded size.
pub(crate) struct B64Sink {
    stream: B64Stream,
    raw: Vec<u8>,
    cap: usize,
}

impl B64Sink {
    /// An empty sink that refuses to hold more than `cap` decoded bytes.
    pub(crate) fn new(cap: usize) -> B64Sink {
        B64Sink {
            stream: B64Stream::new(),
            raw: Vec::new(),
            cap,
        }
    }

    /// Decodes one slice of the payload.
    pub(crate) fn feed(&mut self, data: &[u8]) -> Fed {
        feed_capped(&mut self.stream, data, &mut self.raw, self.cap)
    }

    /// The decoded bytes, or `None` when the base64 ends mid-group or the cap is passed.
    pub(crate) fn finish(self) -> Option<Vec<u8>> {
        let B64Sink {
            stream,
            mut raw,
            cap,
        } = self;
        stream.finish(&mut raw).ok()?;
        (raw.len() <= cap).then_some(raw)
    }
}
