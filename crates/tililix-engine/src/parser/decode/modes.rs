//! Mode lists: SM, RM, DECSET, DECRST, XTSAVE and XTRESTORE wrap their numbers unchanged.

use crate::parser::action::{Action, ModeOp, ModeVerb};
use crate::parser::event::Csi;
use crate::parser::registry::{Decoded, Skip};

/// A mode sequence as one action holding the list, applied in order; an empty list is malformed.
///
/// Unknown numbers pass through: the mode table (behaviour) decides, and DECRQM needs them.
pub(crate) fn mode_list<'a>(csi: &Csi<'a>, op: ModeVerb, ansi: bool) -> Decoded<'a> {
    if csi.params.is_empty() {
        return Err(Skip::Malformed);
    }
    Ok(Action::Mode(ModeOp {
        op,
        ansi,
        modes: csi.params,
    }))
}
