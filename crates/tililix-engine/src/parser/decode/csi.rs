//! The CSI families whose grammar is more than a count: erase modes, tab control, margins, cursor style,
//! status reports, key-protocol sequences. Each follows libghostty's rule for which parameter lists are
//! valid; anything else is `Malformed` and changes nothing.

use super::{nz, param};
use crate::parser::action::{
    Action, CursorStyleOp, Dsr, EraseOp, FlagSet, KittyKeyboardOp, MarginOp, ProtectionOp, Query,
    TabStopOp,
};
use crate::parser::event::Csi;
use crate::parser::protocol::{CursorShape, EraseDisplay, EraseLine, StatusDisplay};
use crate::parser::registry::{Decoded, Skip};

/// ED and DECSED: 0, 1, 2, 3 or 22.
pub(crate) fn erase_display(csi: &Csi<'_>, selective: bool) -> Decoded<'static> {
    let mode = match param(csi.params, 0) {
        0 => EraseDisplay::Below,
        1 => EraseDisplay::Above,
        2 => EraseDisplay::All,
        3 => EraseDisplay::Scrollback,
        22 => EraseDisplay::ScrollThenClear,
        _ => return Err(Skip::Malformed),
    };
    Ok(Action::Erase(EraseOp::Display { mode, selective }))
}

/// EL and DECSEL: 0, 1 or 2 (libghostty rejects 4).
pub(crate) fn erase_line(csi: &Csi<'_>, selective: bool) -> Decoded<'static> {
    let mode = match param(csi.params, 0) {
        0 => EraseLine::Right,
        1 => EraseLine::Left,
        2 => EraseLine::All,
        _ => return Err(Skip::Malformed),
    };
    Ok(Action::Erase(EraseOp::Line { mode, selective }))
}

/// CTC: 0 sets, 2 clears here, 5 clears all.
pub(crate) fn tab_control(csi: &Csi<'_>) -> Decoded<'static> {
    let op = match param(csi.params, 0) {
        0 => TabStopOp::SetHere,
        2 => TabStopOp::ClearHere,
        5 => TabStopOp::ClearAll,
        _ => return Err(Skip::Malformed),
    };
    Ok(Action::TabStop(op))
}

/// TBC: 0 clears here, 3 clears all.
pub(crate) fn tab_clear(csi: &Csi<'_>) -> Decoded<'static> {
    let op = match param(csi.params, 0) {
        0 => TabStopOp::ClearHere,
        3 => TabStopOp::ClearAll,
        _ => return Err(Skip::Malformed),
    };
    Ok(Action::TabStop(op))
}

/// DECST8C: only `CSI ? 5 W`.
pub(crate) fn tab_reset(csi: &Csi<'_>) -> Decoded<'static> {
    match param(csi.params, 0) {
        5 => Ok(Action::TabStop(TabStopOp::ResetDefault)),
        _ => Err(Skip::Malformed),
    }
}

/// DECSCUSR: 0 is the default, 1 to 6 alternate blinking and steady block, underline, bar.
pub(crate) fn cursor_style(csi: &Csi<'_>) -> Decoded<'static> {
    let style = match param(csi.params, 0) {
        0 => CursorStyleOp::Default,
        n @ 1..=6 => CursorStyleOp::Set {
            shape: match n {
                1 | 2 => CursorShape::Block,
                3 | 4 => CursorShape::Underline,
                _ => CursorShape::Bar,
            },
            blink: n % 2 == 1,
        },
        _ => return Err(Skip::Malformed),
    };
    Ok(Action::CursorStyle(style))
}

/// DECSCA: 1 protects, 0 and 2 stop protecting.
pub(crate) fn protection(csi: &Csi<'_>) -> Decoded<'static> {
    match param(csi.params, 0) {
        1 => Ok(Action::Protection(ProtectionOp::DecOn)),
        0 | 2 => Ok(Action::Protection(ProtectionOp::DecOff)),
        _ => Err(Skip::Malformed),
    }
}

/// DECSASD: 0 main display, 1 status line.
pub(crate) fn status_display(csi: &Csi<'_>) -> Decoded<'static> {
    match param(csi.params, 0) {
        0 => Ok(Action::StatusDisplay(StatusDisplay::Main)),
        1 => Ok(Action::StatusDisplay(StatusDisplay::StatusLine)),
        _ => Err(Skip::Malformed),
    }
}

/// DECSTBM: a missing or zero edge is the default.
pub(crate) fn top_bottom(csi: &Csi<'_>) -> Decoded<'static> {
    Ok(Action::Margins(MarginOp::TopBottom {
        top: nz(csi.params, 0),
        bottom: nz(csi.params, 1),
    }))
}

/// `CSI s`: bare is save cursor or DECSLRM by mode 69, with parameters it is DECSLRM.
pub(crate) fn left_right(csi: &Csi<'_>) -> Decoded<'static> {
    if csi.params.is_empty() {
        return Ok(Action::Margins(MarginOp::LeftRightOrSaveCursor));
    }
    Ok(Action::Margins(MarginOp::LeftRight {
        left: nz(csi.params, 0),
        right: nz(csi.params, 1),
    }))
}

/// XTSHIFTESCAPE: 0 or 1.
pub(crate) fn mouse_shift(csi: &Csi<'_>) -> Decoded<'static> {
    match param(csi.params, 0) {
        0 => Ok(Action::MouseShiftCapture(false)),
        1 => Ok(Action::MouseShiftCapture(true)),
        _ => Err(Skip::Malformed),
    }
}

/// DSR: 5 and 6 plain, `?` 6, 996 and 998.
pub(crate) fn device_status(csi: &Csi<'_>, question: bool) -> Decoded<'static> {
    let dsr = match (question, param(csi.params, 0)) {
        (false, 5) => Dsr::OperatingStatus,
        (false, 6) => Dsr::CursorPosition,
        (true, 6) => Dsr::CursorPositionDec,
        (true, 996) => Dsr::ColourScheme,
        (true, 998) => Dsr::Visibility,
        _ => return Err(Skip::Malformed),
    };
    Ok(Action::Query(Query::DeviceStatus(dsr)))
}

/// `CSI > Ps ; Pv m`: format 4 selects the other-keys level (numeric with `;2`), 0 to 2 reset it.
pub(crate) fn modify_other_keys(csi: &Csi<'_>) -> Decoded<'static> {
    let level = match (csi.params.first(), param(csi.params, 1)) {
        (None | Some(0..=2), _) => None,
        (Some(4), 2) => Some(2),
        (Some(4), _) => Some(0),
        _ => return Err(Skip::Malformed),
    };
    Ok(Action::ModifyOtherKeys(level))
}

/// The low five bits a Kitty keyboard flag set may use.
fn flags5(value: u16) -> Result<u8, Skip> {
    u8::try_from(value)
        .ok()
        .filter(|flags| *flags < 32)
        .ok_or(Skip::Malformed)
}

/// `CSI > flags u`: exactly one parameter carries the flags, anything else pushes 0.
pub(crate) fn kitty_push(csi: &Csi<'_>) -> Decoded<'static> {
    let flags = match csi.params {
        [one] => flags5(*one)?,
        _ => 0,
    };
    Ok(Action::KittyKeyboard(KittyKeyboardOp::Push(flags)))
}

/// `CSI < n u`: exactly one parameter is the count, anything else pops 1.
pub(crate) fn kitty_pop(csi: &Csi<'_>) -> Decoded<'static> {
    let count = match csi.params {
        [one] => *one,
        _ => 1,
    };
    Ok(Action::KittyKeyboard(KittyKeyboardOp::Pop(count)))
}

/// `CSI = flags ; how u`: flags default to 0, how to 1 (replace), 2 (or), 3 (and not).
pub(crate) fn kitty_set(csi: &Csi<'_>) -> Decoded<'static> {
    let flags = match csi.params.first() {
        Some(first) => flags5(*first)?,
        None => 0,
    };
    let how = match csi.params.get(1) {
        None | Some(1) => FlagSet::Replace,
        Some(2) => FlagSet::Or,
        Some(3) => FlagSet::AndNot,
        Some(_) => return Err(Skip::Malformed),
    };
    Ok(Action::KittyKeyboard(KittyKeyboardOp::Set { flags, how }))
}
