//! DCS payload decoders: DECRQSS and XTGETTCAP. Filled in by the SGR/DCS/window plan.

use crate::parser::event::Dcs;
use crate::parser::registry::{Decoded, Skip};

/// `DCS $ q Pt ST`: until the DCS plan lands the request is unsupported.
pub(crate) fn decode_decrqss<'a>(_dcs: &Dcs<'a>) -> Decoded<'a> {
    Err(Skip::Unsupported)
}

/// `DCS + q Pt ST`: until the DCS plan lands the request is unsupported.
pub(crate) fn decode_xtgettcap<'a>(_dcs: &Dcs<'a>) -> Decoded<'a> {
    Err(Skip::Unsupported)
}
