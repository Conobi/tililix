//! SGR: the row wraps the parameter list; the attribute iterator is the SGR plan's.

use crate::parser::action::{Action, SgrParams};
use crate::parser::event::Csi;
use crate::parser::registry::Decoded;

/// `CSI Pm m`: hands the list on untouched, an empty list meaning reset.
pub(crate) fn decode_sgr<'a>(csi: &Csi<'a>) -> Decoded<'a> {
    Ok(Action::Sgr(SgrParams::new(csi.params, csi.colons)))
}
