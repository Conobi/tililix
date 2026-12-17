//! Replacement of the scalars that must not travel in copied text.

/// Whether the nine bidirectional override, embedding and isolate controls are replaced by a
/// space. They are format characters, not controls, so the control strip misses them, and they
/// let a program show one text while the copy holds another; the paste path replaces them too.
pub const REPLACE_REORDER_CONTROLS: bool = true;

/// Whether `c` is written as a space: C0, DEL, C1, and with `reorder` the reorder controls
/// U+202A-U+202E and U+2066-U+2069. Marks, joiners, zero-width and tag characters never are.
pub fn is_replaced(c: char, reorder: bool) -> bool {
    matches!(c, '\u{0}'..='\u{1f}' | '\u{7f}'..='\u{9f}')
        || (reorder && matches!(c, '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}'))
}

/// Bytes of the replaced scalar starting at `i` (0 when none). Valid UTF-8 only: a `0xC2` or
/// `0xE2` byte is always a lead byte, so no scalar is cut.
fn replaced_len(b: &[u8], i: usize, reorder: bool) -> usize {
    let at = |k: usize| b.get(i.saturating_add(k)).copied();
    match (at(0), at(1), at(2)) {
        (Some(x), _, _) if x < 0x20 || x == 0x7F => 1,
        (Some(0xC2), Some(0x80..=0x9F), _) => 2,
        (Some(0xE2), Some(0x80), Some(0xAA..=0xAE)) if reorder => 3,
        (Some(0xE2), Some(0x81), Some(0xA6..=0xA9)) if reorder => 3,
        _ => 0,
    }
}

/// Whether `b` can start a replaced scalar: a C0 byte, DEL, or the lead of a C1 or reorder scalar.
#[inline(always)]
fn can_start(b: u8) -> bool {
    b < 0x20 || b == 0x7F || b == 0xC2 || b == 0xE2
}

/// The first index at or after `i` where a replaced scalar may start.
fn next_candidate(b: &[u8], i: usize) -> usize {
    let rest = b.get(i..).unwrap_or(&[]);
    i.saturating_add(
        rest.iter()
            .position(|&x| can_start(x))
            .unwrap_or(rest.len()),
    )
}

/// `text` with every replaced scalar written as one space: the input itself, without a copy, when
/// nothing is replaced; otherwise `scratch` (cleared first) holds the result. The output has the
/// same number of scalars and is never longer.
pub fn scrub<'a>(text: &'a str, reorder: bool, scratch: &'a mut String) -> &'a str {
    let b = text.as_bytes();
    let mut i = 0_usize;
    loop {
        i = next_candidate(b, i);
        if i >= b.len() {
            return text;
        }
        if replaced_len(b, i, reorder) != 0 {
            break;
        }
        i = i.saturating_add(1);
    }
    scratch.clear();
    let mut from = 0_usize;
    while i < b.len() {
        let n = replaced_len(b, i, reorder);
        if n == 0 {
            i = next_candidate(b, i.saturating_add(1));
            continue;
        }
        scratch.push_str(text.get(from..i).unwrap_or(""));
        scratch.push(' ');
        i = i.saturating_add(n);
        from = i;
    }
    scratch.push_str(text.get(from..).unwrap_or(""));
    scratch.as_str()
}
