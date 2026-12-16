//! OSC 133: semantic prompt marks and their options.

use super::split_once;
use crate::parser::action::{Action, PromptKind, PromptLine, PromptMark, Redraw};
use crate::parser::event::Osc;
use crate::parser::registry::{Decoded, Skip};

/// OSC 133: a mark letter, then optionally `;` and `key=value` options (unknown options are ignored).
pub(crate) fn prompt<'a>(osc: &Osc<'a>) -> Decoded<'a> {
    let (&letter, rest) = osc.payload.split_first().ok_or(Skip::Malformed)?;
    let kind = match letter {
        b'L' => PromptKind::FreshLine,
        b'A' => PromptKind::PromptStart,
        b'N' => PromptKind::NewCommand,
        b'P' => PromptKind::PromptText,
        b'B' => PromptKind::InputStart,
        b'I' => PromptKind::InputToEol,
        b'C' => PromptKind::OutputStart,
        b'D' => PromptKind::CommandEnd,
        _ => return Err(Skip::Malformed),
    };
    let options: &[u8] = if rest.is_empty() {
        &[]
    } else if kind == PromptKind::FreshLine {
        return Err(Skip::Malformed);
    } else {
        rest.strip_prefix(b";").ok_or(Skip::Malformed)?
    };
    let prompt_line = option(options, b"k").and_then(|v| match v {
        b"i" => Some(PromptLine::Initial),
        b"r" => Some(PromptLine::Right),
        b"c" => Some(PromptLine::Continuation),
        b"s" => Some(PromptLine::Secondary),
        _ => None,
    });
    let redraw = option(options, b"redraw").and_then(|v| match v {
        b"0" => Some(Redraw::False),
        b"1" => Some(Redraw::True),
        b"last" => Some(Redraw::Last),
        _ => None,
    });
    let aid = option(options, b"aid").and_then(|v| core::str::from_utf8(v).ok());
    let exit_code = if kind == PromptKind::CommandEnd {
        options
            .split(|&b| b == b';')
            .next()
            .and_then(|first| core::str::from_utf8(first).ok()?.parse::<i32>().ok())
    } else {
        None
    };
    Ok(Action::Prompt(PromptMark {
        kind,
        prompt_line,
        redraw,
        exit_code,
        aid,
        continuation: matches!(
            prompt_line,
            Some(PromptLine::Continuation | PromptLine::Secondary)
        ),
    }))
}

/// The value of the first `key=value` item whose key is `key` (a matching key with a bad value still wins).
fn option<'a>(options: &'a [u8], key: &[u8]) -> Option<&'a [u8]> {
    options.split(|&b| b == b';').find_map(|item| {
        let (k, v) = split_once(item, b'=')?;
        (k == key).then_some(v)
    })
}
