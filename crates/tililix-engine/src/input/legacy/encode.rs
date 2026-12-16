//! `encode_key`, the entry point of the key encoder, and the legacy flow behind it.

use super::bytes::{mods_param, KeyBytes, OutputFull};
use super::ctrl::ctrl_seq;
use super::event::{binding_mods, KeyError, KeyEvent, KeyModes, MAX_KEY_TEXT};
use super::key::{Key, KeyAction};
use super::seam;
use super::tables;
use crate::input::Mods;

const ESC: u8 = 0x1B;

/// Encodes one key event into the bytes to write to the PTY.
///
/// Pure and total: the same `(event, modes)` always gives the same bytes. An empty result
/// means "send nothing" and the host never falls back to raw text on it. Any Kitty flag
/// selects the Kitty path, otherwise the legacy xterm path runs.
///
/// # Errors
///
/// `TextTooLong` iff the action is a press or repeat, the event is not composing and the
/// text is over [`MAX_KEY_TEXT`] bytes, whichever path would have used it; no bytes are
/// produced. Releases and composing events never fail, so the host can predict the error.
pub fn encode_key(event: &KeyEvent<'_>, modes: &KeyModes) -> Result<KeyBytes, KeyError> {
    let live = matches!(event.action, KeyAction::Press | KeyAction::Repeat) && !event.composing;
    if live && event.text.as_str().len() > MAX_KEY_TEXT {
        return Err(KeyError::TextTooLong);
    }
    // A control scalar is never a character to send: read it as unknown on every path.
    let unshifted = event.unshifted.filter(|c| !c.is_control());
    let out = if modes.kitty.is_empty() {
        legacy(event, modes, unshifted)
    } else {
        seam::encode_kitty(event, modes, unshifted)
    };
    // The legacy path writes at most 128 bytes and the Kitty path at most 32 + 4 per text byte
    // (544), so the buffer cannot fill; TextTooLong is the only error a host handles.
    out.map_err(|OutputFull| KeyError::TextTooLong)
}

/// The scalar of `text` when it is exactly one.
fn single_scalar(text: &str) -> Option<char> {
    let mut chars = text.chars();
    let first = chars.next()?;
    chars.next().is_none().then_some(first)
}

/// The legacy xterm flow, step for step as Ghostty's `legacy` (comments give the order).
pub(crate) fn legacy(
    event: &KeyEvent<'_>,
    modes: &KeyModes,
    unshifted: Option<char>,
) -> Result<KeyBytes, OutputFull> {
    let mut out = KeyBytes::EMPTY;
    // 1. The legacy path answers presses and repeats, never a composition.
    if !matches!(event.action, KeyAction::Press | KeyAction::Repeat) || event.composing {
        return Ok(out);
    }
    let text = event.text.as_str();
    // The binding mods the Alt checks read: what the toolkit did not consume to make the text.
    let effective = if text.is_empty() {
        event.mods
    } else {
        event.mods.without(event.consumed_mods)
    };
    let alt_held = effective.contains(Mods::ALT);

    // 2. PC-style function keys win.
    let keypad_app = modes.keypad_application && !modes.ignore_keypad_with_numlock;
    if let Some(row) = tables::find(
        event.key,
        event.mods,
        modes.cursor_keys_application,
        keypad_app,
        modes.modify_other_keys_2,
    ) {
        // Committed text beats the key's own byte: an input-method commit of Backspace
        // edits the preedit (nothing is sent), and Enter or Escape with text send the text
        // through the rest of the flow, so Alt, modifyOtherKeys and fixterms still apply.
        let text_wins = match (text.is_empty(), event.key) {
            (false, Key::Backspace) => return Ok(out),
            (false, Key::Enter | Key::Escape) => true,
            _ => false,
        };
        if !text_wins {
            row.write(event.mods, modes.backarrow_sends_bs, &mut out)?;
            return Ok(out);
        }
    }

    // 3. modifyOtherKeys state 2: any single scalar with a modifier.
    let single = single_scalar(text);
    if modes.modify_other_keys_2 {
        if let Some(c) = single {
            let bound = binding_mods(event.mods);
            let control_input = matches!(c, '\u{40}'..='\u{7f}')
                || !bound.without(Mods::SHIFT).is_empty()
                || c == ' ';
            if control_input && !bound.is_empty() {
                out.modify_other(mods_param(bound), c)?;
                return Ok(out);
            }
        }
    }

    // 4. Ctrl+key to a C0 byte; the Meta prefix does not depend on mode 1036.
    if let Some(byte) = ctrl_seq(event.key, text, unshifted, event.mods) {
        if alt_held {
            out.push_slice(&[ESC, byte])?;
        } else {
            out.push_slice(&[byte])?;
        }
        return Ok(out);
    }

    // 5. No text: only the Alt prefix of the unshifted character can apply.
    if text.is_empty() {
        alt_prefix(&mut out, event, alt_held, modes, unshifted)?;
        return Ok(out);
    }

    // 6. Fixterms CSI u for Ctrl with exactly one scalar; every modifier but Super is sent.
    if event.mods.contains(Mods::CTRL) {
        if let Some(c) = single {
            let mut sent = binding_mods(event.mods).without(Mods::SUPER);
            let c = if sent.contains(Mods::SHIFT) && c.is_ascii_uppercase() {
                c.to_ascii_lowercase()
            } else {
                c
            };
            // Shift that made the character (the unshifted one differs) is not a modifier.
            if unshifted != Some(c) {
                sent = sent.without(Mods::SHIFT);
            }
            out.csi_u(c, mods_param(sent))?;
            return Ok(out);
        }
    }

    // 7. The Alt prefix of the text.
    if alt_prefix(&mut out, event, alt_held, modes, unshifted)? {
        return Ok(out);
    }

    // 8. Otherwise the text as is (Super+key sends text on Linux).
    out.push_text(event.text)?;
    Ok(out)
}

/// ESC then one scalar when Alt is held and mode 1036 is on; true when it wrote.
///
/// The scalar is the text when it is exactly one scalar, or the unshifted character when
/// there is no text. Text of two or more scalars is not prefixed (an input-method commit,
/// where Alt means nothing, and it keeps "ESC then at most one scalar" provable).
fn alt_prefix(
    out: &mut KeyBytes,
    event: &KeyEvent<'_>,
    alt_held: bool,
    modes: &KeyModes,
    unshifted: Option<char>,
) -> Result<bool, OutputFull> {
    if !alt_held || !modes.alt_sends_escape_prefix {
        return Ok(false);
    }
    let text = event.text.as_str();
    if text.is_empty() {
        return match unshifted {
            Some(c) => out.push_meta_char(c),
            None => Ok(false),
        };
    }
    if single_scalar(text).is_some() {
        out.push_meta_text(event.text)?;
        return Ok(true);
    }
    Ok(false)
}
