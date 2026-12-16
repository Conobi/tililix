//! XTWINOPS (`CSI Ps ; ... t`): decoded by the first parameter. Only the forms the engine acts on exist:
//! resize, the four size reports and the title stack. Every other form is `Unsupported`, and the title
//! report (`CSI 21 t`) is parsed and never answered (no setting).

use super::param;
use crate::parser::action::{Action, Query, SizeQuery, WindowOp};
use crate::parser::event::Csi;
use crate::parser::registry::{Decoded, Skip};

/// `CSI Ps t`: see the module docs; the registry guarantees at least one parameter.
pub(crate) fn decode_xtwinops<'a>(csi: &Csi<'a>) -> Decoded<'a> {
    let p = csi.params;
    let count = p.len();
    match param(p, 0) {
        8 if count <= 3 => Ok(Action::Window(WindowOp::ResizeChars {
            rows: param(p, 1),
            cols: param(p, 2),
        })),
        14 if count == 1 => size(SizeQuery::TextPixels),
        16 if count == 1 => size(SizeQuery::CellPixels),
        18 if count == 1 => size(SizeQuery::TextChars),
        19 if count == 1 => size(SizeQuery::ScreenChars),
        21 if count == 1 => Err(Skip::Ignored),
        8 | 14 | 16 | 18 | 19 | 21 => Err(Skip::Malformed),
        22 | 23 => title_stack(p),
        _ => Err(Skip::Unsupported),
    }
}

/// A size report request.
fn size(query: SizeQuery) -> Decoded<'static> {
    Ok(Action::Query(Query::Size(query)))
}

/// `CSI 22 ; Ps [; index] t` pushes and `CSI 23 ...` pops the window title: sub-parameter 0 (also when
/// absent) or 2; 1 is the icon title alone and is ignored; the stack index is not used.
fn title_stack(p: &[u16]) -> Decoded<'static> {
    if p.len() > 3 {
        return Err(Skip::Malformed);
    }
    let op = if param(p, 0) == 22 {
        WindowOp::TitlePush
    } else {
        WindowOp::TitlePop
    };
    match param(p, 1) {
        0 | 2 => Ok(Action::Window(op)),
        1 => Err(Skip::Ignored),
        _ => Err(Skip::Malformed),
    }
}
