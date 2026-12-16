//! The Kitty key flow, step for step as libghostty's `kitty()` (comments give the order).

use super::entries::{entry_for, KittyEntry};
use super::sequence::{Event, KittyMods, Sequence};
use crate::input::legacy::bytes::{KeyBytes, OutputFull};
use crate::input::{Key, KeyAction, KeyEvent, KeyText, KittyFlags, Mods, MAX_KEY_TEXT};

/// The four modifiers that make a key a binding; locks and side bits dropped.
const fn binding_mods(mods: Mods) -> Mods {
    Mods::from_bits_truncate(mods.bits() & 0x000F)
}

/// Encodes `event` under the non-empty Kitty `flags`.
///
/// The caller (`encode_key`) has checked the text limit and read a control `unshifted` as
/// `None`, so the output is at most 32 + 4 x 128 bytes and `OutputFull` cannot happen. The
/// result is built in a local buffer and returned whole: an error never leaves a prefix.
pub(crate) fn encode(
    event: &KeyEvent<'_>,
    flags: KittyFlags,
    unshifted: Option<char>,
) -> Result<KeyBytes, OutputFull> {
    let mut out = KeyBytes::EMPTY;
    // A live event with over-long text was refused by `encode_key`. A release or a composing
    // event can still carry it; the 544-byte bound holds for 128 bytes of text, and such an
    // event must never fail (the documented contract of `encode_key`), so its text is ignored, as the legacy
    // path ignores the text of those events.
    let key_text = if event.text.as_str().len() > MAX_KEY_TEXT {
        KeyText::EMPTY
    } else {
        event.text
    };
    let text = key_text.as_str();
    let released = event.action == KeyAction::Release;
    let report_all = flags.contains(KittyFlags::REPORT_ALL);

    // 1. Only presses and repeats unless report-events; Enter, Tab and Backspace releases
    //    also need report-all.
    if released {
        if !flags.contains(KittyFlags::REPORT_EVENTS) {
            return Ok(out);
        }
        if !report_all && matches!(event.key, Key::Enter | Key::Backspace | Key::Tab) {
            return Ok(out);
        }
    }

    // 2. The binding modifiers: what the toolkit did not consume to make the text.
    let effective = if text.is_empty() {
        event.mods
    } else {
        event.mods.without(event.consumed_mods)
    };
    let binding = binding_mods(effective);

    // 3. The row of the key, or its unshifted scalar as a `u` row.
    let entry = entry_for(event.key)
        .or_else(|| unshifted.map(|scalar| KittyEntry::from_scalar(event.key, scalar)));

    // 4. Composition: only modifier rows go on, and only under report-all (step 8).
    if event.composing {
        if !entry.is_some_and(|row| row.modifier) {
            return Ok(out);
        }
    } else {
        // 5. An input-method commit on Enter is sent as text; on Backspace it edits the
        //    preedit and sends nothing. This runs before the release and report-all rules.
        if !text.is_empty() {
            match event.key {
                Key::Backspace => return Ok(out),
                Key::Enter => {
                    out.push_text(key_text)?;
                    return Ok(out);
                }
                _ => {}
            }
        }
        if !report_all {
            // 6. Enter, Tab and Backspace keep their legacy bytes without modifiers, so a
            //    shell can still run `reset` after a program that forgot to clear the flags.
            if binding.is_empty() {
                let plain: Option<&[u8]> = match event.key {
                    Key::Enter => Some(b"\r"),
                    Key::Tab => Some(b"\t"),
                    Key::Backspace => Some(b"\x7f"),
                    _ => None,
                };
                if let Some(bytes) = plain {
                    out.push_slice(bytes)?;
                    return Ok(out);
                }
            }
            // 7. Text with no binding modifier is sent as is (never for a release, which has
            //    its own encoding). `KeyText` is printable by construction.
            if !text.is_empty() && binding.is_empty() && !released {
                out.push_text(key_text)?;
                return Ok(out);
            }
        }
    }

    // 8. No row and no scalar: the text of a pure text event, never for a release.
    let Some(entry) = entry else {
        if !released && !text.is_empty() {
            out.push_text(key_text)?;
        }
        return Ok(out);
    };
    if entry.modifier && !report_all {
        return Ok(out);
    }

    // 9. The sequence. The modifier parameter reads every modifier, not only the effective ones.
    let mut sequence = Sequence::new(
        entry.code,
        entry.final_byte,
        KittyMods::from_mods(event.mods),
    );
    if flags.contains(KittyFlags::REPORT_EVENTS) {
        sequence.event = match event.action {
            KeyAction::Press => Event::Press,
            KeyAction::Repeat => Event::Repeat,
            KeyAction::Release => Event::Release,
        };
    }
    if flags.contains(KittyFlags::REPORT_ALTERNATES) {
        sequence.alternates = alternates(event.key, entry.code, sequence.mods, text);
    }
    if flags.contains(KittyFlags::REPORT_ASSOCIATED)
        && sequence.event != Event::Release
        && !sequence.mods.prevents_text()
    {
        sequence.text = key_text;
    }
    sequence.write(&mut out)?;
    Ok(out)
}

/// The shifted and base-layout alternates of a key.
///
/// None for a control number (Enter, Tab, Escape, Backspace, the cursor and `~` keys). The
/// shifted alternate is the text's first scalar when it differs from the key's number and
/// Shift is held; the base-layout alternate is the physical key's own character when it
/// differs from the number and from the text, and the text is at most one scalar.
fn alternates(key: Key, code: u32, mods: KittyMods, text: &str) -> [Option<char>; 2] {
    if code < 0x20 || code == 0x7F {
        return [None, None];
    }
    let base = key.codepoint().filter(|b| u32::from(*b) != code);
    let mut scalars = text.chars();
    match scalars.next() {
        Some(first) => {
            let shifted = (u32::from(first) != code && mods.has_shift()).then_some(first);
            let single = scalars.next().is_none();
            [shifted, base.filter(|b| *b != first && single)]
        }
        None => [None, base],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn binding_is_the_four_low_bits() {
        for bits in 0..1024u16 {
            let mods = Mods::from_bits_truncate(bits);
            assert_eq!(binding_mods(mods).bits(), bits & 0x000F, "{bits:#x}");
        }
        assert_eq!(
            binding_mods(Mods::CAPS_LOCK | Mods::NUM_LOCK | Mods::CTRL_SIDE),
            Mods::from_bits_truncate(0)
        );
    }

    #[test]
    fn alternates_of_a_control_number_are_none() {
        let shift = KittyMods::from_mods(Mods::SHIFT);
        for code in [9, 13, 27, 127, 1, 2, 3] {
            assert_eq!(
                alternates(Key::KeyA, code, shift, "A"),
                [None, None],
                "{code}"
            );
        }
        assert_eq!(alternates(Key::KeyA, 97, shift, "A"), [Some('A'), None]);
    }
}
