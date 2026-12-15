//! Events to actions: the `Decoder`, its counters and the parameter helpers the registry rows share.
//!
//! The registry owns the dispatch (`registry::decode_*` match on the sequence key); this module owns what
//! happens around it: the counters, the pass-through of text and stream events, and the decoders of the
//! families whose grammar is more than a count. `sgr`, `dcs` and `xtwinops` are the extension points of the
//! SGR/DCS/window-operation plan; `modes` holds the mode-list wrappers.

pub(crate) mod csi;
pub mod dcs;
pub mod modes;
pub mod sgr;
pub mod xtwinops;

use super::action::Action;
use super::event::Event;
use super::registry::{self, Decoded, Skip};

/// Counters for events that produced no action, one per reason; an action increments none of them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DecodeStats {
    /// Events no registry row matches.
    pub unknown: u64,
    /// Events a row matches but the engine does not implement.
    pub unsupported: u64,
    /// Events a row matches whose parameters are out of its grammar.
    pub malformed: u64,
    /// Events parsed and ignored on purpose.
    pub parsed_ignored: u64,
}

/// Turns parser events into actions and counts what it drops.
#[derive(Clone, Debug, Default)]
pub struct Decoder {
    stats: DecodeStats,
}

impl Decoder {
    /// A decoder with zeroed counters.
    pub const fn new() -> Decoder {
        Decoder {
            stats: DecodeStats {
                unknown: 0,
                unsupported: 0,
                malformed: 0,
                parsed_ignored: 0,
            },
        }
    }

    /// The action of `event`, or `None` when it is dropped (and one counter says why).
    pub fn decode<'a>(&mut self, event: Event<'a>) -> Option<Action<'a>> {
        self.decode_result(event).ok()
    }

    /// Like `decode`, but says why an event was dropped.
    pub fn decode_result<'a>(&mut self, event: Event<'a>) -> Decoded<'a> {
        let result = match event {
            Event::Text(text) => return Ok(Action::Print(text)),
            Event::Stream(stream) => return Ok(Action::Stream(stream)),
            Event::Control(byte) => registry::decode_c0(byte),
            Event::Esc(esc) => registry::decode_esc(&esc),
            Event::Csi(csi) => registry::decode_csi(&csi),
            Event::Osc(osc) => registry::decode_osc(&osc),
            Event::Dcs(dcs) => registry::decode_dcs(&dcs),
        };
        if let Err(skip) = result {
            let counter = match skip {
                Skip::Unknown => &mut self.stats.unknown,
                Skip::Unsupported => &mut self.stats.unsupported,
                Skip::Malformed => &mut self.stats.malformed,
                Skip::Ignored => &mut self.stats.parsed_ignored,
            };
            *counter = counter.saturating_add(1);
        }
        result
    }

    /// The counters so far.
    pub const fn stats(&self) -> &DecodeStats {
        &self.stats
    }
}

/// Parameter `i`, 0 when absent (an empty parameter is 0 too).
#[inline]
pub(crate) fn param(params: &[u16], i: usize) -> u16 {
    params.get(i).copied().unwrap_or(0)
}

/// Parameter `i` as a count or 1-based coordinate: absent or 0 is 1.
#[inline]
pub(crate) fn count(params: &[u16], i: usize) -> u16 {
    match params.get(i) {
        Some(&n) if n > 0 => n,
        _ => 1,
    }
}

/// Parameter `i` as an optional edge: absent or 0 is `None`, the default.
#[inline]
pub(crate) fn nz(params: &[u16], i: usize) -> Option<u16> {
    match params.get(i) {
        Some(&n) if n > 0 => Some(n),
        _ => None,
    }
}
