//! OSC unit tests: helpers here, one module per family.

use crate::parser::event::{Osc, Terminator};
use crate::parser::registry::{decode_osc, Decoded};

/// Decodes `payload` as OSC `number`, ended by BEL.
pub(super) fn decode(number: u16, payload: &[u8]) -> Decoded<'_> {
    decode_osc(&Osc {
        number,
        payload,
        terminator: Terminator::Bel,
    })
}

/// Decodes `payload` as OSC `number`, ended by `ESC \`.
pub(super) fn decode_st(number: u16, payload: &[u8]) -> Decoded<'_> {
    decode_osc(&Osc {
        number,
        payload,
        terminator: Terminator::St,
    })
}

mod colour;
mod framing;
mod meta;
mod notify;
mod prompt;
mod props;
mod spec;
mod x11;
