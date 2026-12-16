//! Colour specifications, as libghostty's `RGB.parse` reads them.
//!
//! After trimming spaces and tabs, in order: `#` and 3, 6, 9 or 12 hex digits; an X11 name (ASCII
//! case-insensitive, spaces kept); 3 or 6 bare hex digits; `rgb:r/g/b` with 1 to 4 hex digits per channel;
//! `rgbi:r/g/b` with decimal fractions in `0..=1`. A hex channel scales to 8 bits as
//! `value * 255 / (16^digits - 1)`; an intensity truncates `fraction * 255`. Signs, underscores and
//! exponents are refused in digits (libghostty's `parseInt` takes a sign; that difference is deliberate).

use super::x11;
use crate::parser::protocol::Rgb;

/// Fractional digits that count: libghostty checks the rest and ignores them.
const FRACTION_SCALE: u64 = 1_000_000_000_000_000;

/// The colour a specification names; `None` when it is none of the accepted forms.
pub(super) fn parse(spec: &[u8]) -> Option<Rgb> {
    let text = trim(spec);
    if let Some(hex) = text.strip_prefix(b"#") {
        return match hex.len() {
            3 => triple(hex, 1),
            6 => triple(hex, 2),
            9 => triple(hex, 3),
            12 => triple(hex, 4),
            _ => None,
        };
    }
    if text.is_empty() {
        return None;
    }
    if let Some(rgb) = x11::lookup(text) {
        return Some(rgb);
    }
    match text.len() {
        3 => return triple(text, 1),
        6 => return triple(text, 2),
        _ => {}
    }
    rgb_form(text)
}

/// `value * 255 / (16^digits - 1)` for 1 to 4 digits; `None` past the width or for another digit count.
///
/// The range check is not redundant: 4096 at three digits would otherwise scale to 255.
pub(super) fn scale(value: u32, digits: u32) -> Option<u8> {
    let max: u32 = match digits {
        1 => 0xF,
        2 => 0xFF,
        3 => 0xFFF,
        4 => 0xFFFF,
        _ => return None,
    };
    if value > max {
        return None;
    }
    u8::try_from(value.checked_mul(255)?.checked_div(max)?).ok()
}

/// Strips leading and trailing spaces and tabs (and nothing else).
fn trim(mut text: &[u8]) -> &[u8] {
    while let Some((&b, rest)) = text.split_first() {
        if b == b' ' || b == b'\t' {
            text = rest;
        } else {
            break;
        }
    }
    while let Some((&b, rest)) = text.split_last() {
        if b == b' ' || b == b'\t' {
            text = rest;
        } else {
            break;
        }
    }
    text
}

/// Three channels of `width` hex digits each; `hex` is exactly `3 * width` bytes.
fn triple(hex: &[u8], width: usize) -> Option<Rgb> {
    let (r, rest) = hex.split_at_checked(width)?;
    let (g, b) = rest.split_at_checked(width)?;
    Some(Rgb::new(channel(r)?, channel(g)?, channel(b)?))
}

/// One hex channel of 1 to 4 digits.
fn channel(digits: &[u8]) -> Option<u8> {
    let count = u32::try_from(digits.len()).ok()?;
    let mut value = 0u32;
    for &d in digits {
        value = value
            .checked_mul(16)?
            .checked_add(char::from(d).to_digit(16)?)?;
    }
    scale(value, count)
}

/// `rgb:r/g/b` and `rgbi:r/g/b` (at least `rgb:a/a/a` long, prefix case-sensitive).
fn rgb_form(text: &[u8]) -> Option<Rgb> {
    if text.len() < 9 {
        return None;
    }
    let rest = text.strip_prefix(b"rgb")?;
    let (intensity, rest) = match rest.strip_prefix(b"i") {
        Some(tail) => (true, tail),
        None => (false, rest),
    };
    let body = rest.strip_prefix(b":")?;
    let mut parts = body.splitn(3, |&b| b == b'/');
    let (r, g, b) = (parts.next()?, parts.next()?, parts.next()?);
    let read = |part: &[u8]| {
        if intensity {
            fraction_channel(part)
        } else {
            channel(part)
        }
    };
    Some(Rgb::new(read(r)?, read(g)?, read(b)?))
}

/// An `rgbi` channel: a decimal fraction in `0..=1`, `trunc(fraction * 255)`.
fn fraction_channel(text: &[u8]) -> Option<u8> {
    let (negative, body) = match text.split_first() {
        Some((&b'+', rest)) => (false, rest),
        Some((&b'-', rest)) => (true, rest),
        _ => (false, text),
    };
    let (whole_text, frac_text) = match body.iter().position(|&b| b == b'.') {
        Some(dot) => (body.get(..dot)?, body.get(dot.saturating_add(1)..)?),
        None => (body, &[][..]),
    };
    if whole_text.is_empty() && frac_text.is_empty() {
        return None;
    }
    let mut whole = 0u32;
    for &b in whole_text {
        whole = whole.saturating_mul(10).saturating_add(digit(b)?);
    }
    let (mut frac, mut scale) = (0u64, 1u64);
    for &b in frac_text {
        let d = u64::from(digit(b)?);
        if scale < FRACTION_SCALE {
            frac = frac.saturating_mul(10).saturating_add(d);
            scale = scale.saturating_mul(10);
        }
    }
    let base: u64 = match whole {
        0 => 0,
        1 if frac == 0 => 255,
        _ => return None,
    };
    if negative && (base != 0 || frac != 0) {
        return None;
    }
    let part = frac.saturating_mul(255).checked_div(scale)?;
    u8::try_from(base.saturating_add(part)).ok()
}

/// A decimal digit's value.
fn digit(b: u8) -> Option<u32> {
    char::from(b).to_digit(10)
}
