//! OSC 9 (notification, ConEmu forms, progress) and OSC 777.

use super::split_once;
use crate::parser::action::{Action, PromptKind, PromptMark};
use crate::parser::event::Osc;
use crate::parser::protocol::{Notification, ProgressState};
use crate::parser::registry::{Decoded, Skip};

/// Longest OSC 9;4 payload (after `9;`), in bytes: the spec's progress budget, enforced here because the
/// framer shares OSC 9's 4096-byte slot.
pub(super) const PROGRESS_MAX: usize = 64;

/// What the payload of an OSC 9 is, by libghostty's `osc9.zig` classifier.
enum Form<'a> {
    /// A ConEmu action with no effect here (sleep, message box, tab title, wait, macro, run, environment,
    /// keyboard emulation, comment): never acted on.
    Ignored,
    /// `9;12`: a bare prompt-start mark.
    PromptStart,
    /// `9;9;path`.
    Pwd(&'a [u8]),
    /// `9;4;...`.
    Progress,
    /// Anything else: a notification.
    Plain,
}

/// OSC 9: ConEmu forms first, a notification otherwise.
pub(crate) fn conemu<'a>(osc: &Osc<'a>) -> Decoded<'a> {
    let data = osc.payload;
    match classify(data) {
        Form::Ignored => Err(Skip::Ignored),
        Form::PromptStart => Ok(Action::Prompt(PromptMark {
            kind: PromptKind::PromptStart,
            prompt_line: None,
            redraw: None,
            exit_code: None,
            aid: None,
            continuation: false,
        })),
        Form::Pwd(path) => Ok(Action::Pwd(path)),
        Form::Progress => progress(data),
        Form::Plain => notification(b"", data),
    }
}

/// libghostty's ConEmu rules, quirks included (`9;5x` is "wait for input"; `9;12abc` is a prompt mark).
fn classify(data: &[u8]) -> Form<'_> {
    let at = |i: usize| data.get(i).copied();
    let semi = at(1) == Some(b';');
    match at(0) {
        Some(b'1') => match at(1) {
            Some(b';') => Form::Ignored,
            Some(b'0') => match (data.len(), at(2), at(3)) {
                (2, _, _) | (_, Some(b';'), Some(b'0'..=b'3')) => Form::Ignored,
                _ => Form::Plain,
            },
            Some(b'1') if at(2) == Some(b';') => Form::Ignored,
            Some(b'2') => Form::PromptStart,
            _ => Form::Plain,
        },
        Some(b'2' | b'3' | b'6' | b'7' | b'8') if semi => Form::Ignored,
        Some(b'4') if semi => Form::Progress,
        Some(b'5') => Form::Ignored,
        Some(b'9') if semi => Form::Pwd(data.get(2..).unwrap_or_default()),
        _ => Form::Plain,
    }
}

/// `4;state[;value]` with the state a single digit 0 to 4; anything else is residue.
fn progress(data: &[u8]) -> Decoded<'_> {
    if data.len() > PROGRESS_MAX {
        return Err(Skip::Malformed);
    }
    let value = match (data.get(3), data.get(4..)) {
        (Some(b';'), Some(digits)) => percent(digits),
        _ => None,
    };
    let state = match data.get(2) {
        Some(b'0') => ProgressState::Remove,
        Some(b'1') => ProgressState::Set(value.unwrap_or(0)),
        Some(b'2') => ProgressState::Error(value),
        Some(b'3') => ProgressState::Indeterminate,
        Some(b'4') => ProgressState::Paused(value),
        _ => return notification(b"", data),
    };
    Ok(Action::Progress(state))
}

/// OSC 777: `notify;title;body`; the body keeps further `;`.
pub(crate) fn rxvt_notify<'a>(osc: &Osc<'a>) -> Decoded<'a> {
    let (extension, rest) = split_once(osc.payload, b';').ok_or(Skip::Malformed)?;
    if extension != b"notify" {
        return Err(Skip::Malformed);
    }
    let (title, body) = split_once(rest, b';').ok_or(Skip::Malformed)?;
    notification(title, body)
}

/// A notification with lossy UTF-8 text; empty ones and ConEmu residue are malformed.
///
/// Borrowed when the text is valid; an invalid byte becomes U+FFFD (3 bytes), so the copy is at most 3 times the
/// payload and only that case allocates.
fn notification<'a>(title: &'a [u8], body: &'a [u8]) -> Decoded<'a> {
    if title.is_empty() && (body.is_empty() || is_conemu_residue(body)) {
        return Err(Skip::Malformed);
    }
    Ok(Action::Notify(Notification {
        title: String::from_utf8_lossy(title),
        body: String::from_utf8_lossy(body),
    }))
}

/// Whether `body` matches `^[0-9]+(;|$)`: a ConEmu payload no form claimed (foot's rule, kept from `tililix-vt`).
fn is_conemu_residue(body: &[u8]) -> bool {
    let digits = body.iter().take_while(|b| b.is_ascii_digit()).count();
    digits > 0 && matches!(body.get(digits), None | Some(b';'))
}

/// A run of decimal digits clamped to 100; `None` when empty, not all digits, or past `u64`.
pub(super) fn percent(text: &[u8]) -> Option<u8> {
    if text.is_empty() {
        return None;
    }
    let mut value = 0u64;
    for &b in text {
        value = value
            .checked_mul(10)?
            .checked_add(u64::from(char::from(b).to_digit(10)?))?;
    }
    u8::try_from(value.min(100)).ok()
}
