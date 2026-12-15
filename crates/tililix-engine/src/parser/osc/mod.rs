//! OSC sub-parsers. The registry rows call these functions by name; the OSC plan fills them in.

use crate::parser::event::Osc;
use crate::parser::registry::{Decoded, Skip};

/// OSC 0 and 2.
pub(crate) fn title<'a>(_osc: &Osc<'a>) -> Decoded<'a> {
    Err(Skip::Unsupported)
}

/// OSC 4.
pub(crate) fn palette<'a>(_osc: &Osc<'a>) -> Decoded<'a> {
    Err(Skip::Unsupported)
}

/// OSC 104.
pub(crate) fn palette_reset<'a>(_osc: &Osc<'a>) -> Decoded<'a> {
    Err(Skip::Unsupported)
}

/// OSC 7.
pub(crate) fn pwd<'a>(_osc: &Osc<'a>) -> Decoded<'a> {
    Err(Skip::Unsupported)
}

/// OSC 8.
pub(crate) fn hyperlink<'a>(_osc: &Osc<'a>) -> Decoded<'a> {
    Err(Skip::Unsupported)
}

/// OSC 9: notification, progress, pwd and the ConEmu forms.
pub(crate) fn conemu<'a>(_osc: &Osc<'a>) -> Decoded<'a> {
    Err(Skip::Unsupported)
}

/// OSC 777.
pub(crate) fn rxvt_notify<'a>(_osc: &Osc<'a>) -> Decoded<'a> {
    Err(Skip::Unsupported)
}

/// OSC 133.
pub(crate) fn prompt<'a>(_osc: &Osc<'a>) -> Decoded<'a> {
    Err(Skip::Unsupported)
}

/// OSC 10 to 19.
pub(crate) fn dynamic<'a>(_osc: &Osc<'a>) -> Decoded<'a> {
    Err(Skip::Unsupported)
}

/// OSC 110 to 119.
pub(crate) fn dynamic_reset<'a>(_osc: &Osc<'a>) -> Decoded<'a> {
    Err(Skip::Unsupported)
}
