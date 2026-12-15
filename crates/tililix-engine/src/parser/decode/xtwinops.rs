//! XTWINOPS (`CSI Ps ; ... t`): decoded by the first parameter. Filled in by the SGR/DCS/window plan.

use crate::parser::event::Csi;
use crate::parser::registry::{Decoded, Skip};

/// `CSI Ps t`: until the window-operation plan lands every form is unsupported.
pub(crate) fn decode_xtwinops<'a>(_csi: &Csi<'a>) -> Decoded<'a> {
    Err(Skip::Unsupported)
}
