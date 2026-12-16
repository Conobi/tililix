//! OSC 0 and 2 (title), 7 (working directory), 8 (hyperlink).

use super::split_once;
use crate::parser::action::{Action, Link};
use crate::parser::event::Osc;
use crate::parser::registry::{Decoded, Skip};

/// Longest title the decoder keeps, in bytes (the parser admits 2048).
pub(super) const TITLE_MAX: usize = 1024;
/// Longest hyperlink target, in bytes.
const URI_MAX: usize = 8192;
/// Longest hyperlink parameter list, in bytes (the parser's budget is `URI_MAX + PARAMS_MAX`).
const PARAMS_MAX: usize = 512;

/// OSC 0 and 2: valid UTF-8, cut to `TITLE_MAX` bytes at a scalar boundary. An empty payload clears the title.
pub(crate) fn title<'a>(osc: &Osc<'a>) -> Decoded<'a> {
    let text = core::str::from_utf8(osc.payload).map_err(|_| Skip::Malformed)?;
    Ok(Action::Title(cut_title(text)))
}

/// The longest prefix of `text` of at most `TITLE_MAX` bytes that ends between scalars.
pub(super) fn cut_title(text: &str) -> &str {
    let mut end = TITLE_MAX.min(text.len());
    while !text.is_char_boundary(end) {
        end = end.saturating_sub(1);
    }
    text.get(..end).unwrap_or_default()
}

/// OSC 7: the payload untouched; the host validates it.
pub(crate) fn pwd<'a>(osc: &Osc<'a>) -> Decoded<'a> {
    Ok(Action::Pwd(osc.payload))
}

/// OSC 8: `params;uri`. An empty URI ends the link; `id=` is the only parameter kept.
pub(crate) fn hyperlink<'a>(osc: &Osc<'a>) -> Decoded<'a> {
    let (params, uri) = split_once(osc.payload, b';').ok_or(Skip::Malformed)?;
    if params.len() > PARAMS_MAX || uri.len() > URI_MAX {
        return Err(Skip::Malformed);
    }
    let mut id = None;
    for item in params.split(|&b| b == b':') {
        let Some((key, value)) = split_once(item, b'=') else {
            break;
        };
        if key == b"id" && !value.is_empty() {
            id = Some(core::str::from_utf8(value).map_err(|_| Skip::Malformed)?);
        }
    }
    if uri.is_empty() {
        return if id.is_some() {
            Err(Skip::Malformed)
        } else {
            Ok(Action::Hyperlink(None))
        };
    }
    let uri = core::str::from_utf8(uri).map_err(|_| Skip::Malformed)?;
    Ok(Action::Hyperlink(Some(Link { id, uri })))
}
