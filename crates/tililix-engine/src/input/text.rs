//! Typed text: the one filter between toolkit text and the key encoder.

use std::borrow::Cow;

/// True for the 65 scalars no encoder may copy from text: C0, DEL and C1.
const fn is_control_scalar(c: char) -> bool {
    matches!(c, '\u{0}'..='\u{1f}' | '\u{7f}'..='\u{9f}')
}

/// Text with no C0, DEL or C1 scalar: the only way text enters the key encoder.
///
/// It comes from [`KeyText::new`] or from [`TypedText::as_key_text`]. Both check, so the
/// invariant is a type fact and "the encoder never copies a control byte from text" needs
/// no per-encoder argument.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct KeyText<'a>(&'a str);

/// [`KeyText::new`] refused a string holding a control scalar.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct ControlInText;

impl<'a> KeyText<'a> {
    /// No text.
    pub const EMPTY: KeyText<'static> = KeyText("");

    /// Wraps `text`, or refuses it when any scalar is C0, DEL or C1.
    pub fn new(text: &'a str) -> Result<KeyText<'a>, ControlInText> {
        if text.chars().any(is_control_scalar) {
            Err(ControlInText)
        } else {
            Ok(KeyText(text))
        }
    }

    /// The text, still borrowed from the caller's buffer.
    pub fn as_str(&self) -> &'a str {
        self.0
    }
}

/// What the host does with a typed or committed text.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum TypedText<'a> {
    /// Sanitised text, borrowed when nothing was dropped; empty means "send nothing".
    Text(Cow<'a, str>),
    /// The text holds a newline, carriage return or Tab: route the **original** text
    /// through the paste path (confirmation, then `paste::encode`).
    Paste,
}

impl TypedText<'_> {
    /// The text as a [`KeyText`] for the `Text` arm, `None` for `Paste`.
    ///
    /// Checks again instead of trusting the variant, so a hand-built `Text` holding a
    /// control scalar yields `None`; for the output of [`classify_typed_text`] it is always `Some`.
    pub fn as_key_text(&self) -> Option<KeyText<'_>> {
        match self {
            TypedText::Text(text) => KeyText::new(text).ok(),
            TypedText::Paste => None,
        }
    }
}

/// What the scan decided at a special byte.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Class {
    /// A newline, carriage return or Tab: the whole text goes to the paste path.
    Paste,
    /// A control scalar of this many bytes: leave it out.
    Drop(usize),
    /// Not a control: a `0xC2` that starts U+00A0 to U+00BF.
    Keep,
}

/// True for the bytes the scan stops at: C0 (below 0x20), DEL and 0xC2, the lead byte of
/// U+0080 to U+00BF, of which only U+0080 to U+009F are controls.
const fn is_special(byte: u8) -> bool {
    byte < 0x20 || byte == 0x7F || byte == 0xC2
}

/// True when some byte of `word` satisfies [`is_special`], eight bytes at a time.
///
/// `(x - 0x01..01) & !x & 0x80..80` is non-zero exactly when some byte of `x` is zero, and
/// `(x - 0x20..20) & !x & 0x80..80` exactly when some byte is below 0x20 (valid for a bound up
/// to 0x80); XOR with a repeated byte turns "equals" into "is zero". Both are exact for
/// existence: with no byte under the bound no subtraction borrows and a byte of 0x80 or more is
/// masked by `!x`, and the lowest byte under the bound always sets its high bit. Only the bytes
/// above a true hit can be flagged wrongly (by the borrow), which the scan never reads: it uses
/// the answer as "somewhere in this word" and finds the position byte by byte.
const fn has_special(word: u64) -> bool {
    const LOW: u64 = 0x0101_0101_0101_0101;
    const HIGH: u64 = 0x8080_8080_8080_8080;
    let below = word.wrapping_sub(0x2020_2020_2020_2020) & !word & HIGH;
    let del = word ^ 0x7F7F_7F7F_7F7F_7F7F;
    let del = del.wrapping_sub(LOW) & !del & HIGH;
    let lead = word ^ 0xC2C2_C2C2_C2C2_C2C2;
    let lead = lead.wrapping_sub(LOW) & !lead & HIGH;
    (below | del | lead) != 0
}

/// Index of the first special byte at or after `from`, or `None`.
fn next_special(bytes: &[u8], from: usize) -> Option<usize> {
    let mut at = from;
    // Skip whole words that hold no special byte.
    while let Some(word) = bytes
        .get(at..at.wrapping_add(8))
        .and_then(|chunk| <[u8; 8]>::try_from(chunk).ok())
    {
        if has_special(u64::from_le_bytes(word)) {
            break;
        }
        at = at.wrapping_add(8);
    }
    // The word that holds one, or the last few bytes: one at a time.
    while let Some(&byte) = bytes.get(at) {
        if is_special(byte) {
            return Some(at);
        }
        at = at.wrapping_add(1);
    }
    None
}

/// What the special byte at `bytes[at]` starts. The text is valid UTF-8, so a `0xC2` is
/// always a lead byte and its continuation byte follows it.
fn classify_at(bytes: &[u8], at: usize) -> Class {
    match bytes.get(at) {
        Some(b'\n' | b'\r' | b'\t') => Class::Paste,
        Some(0xC2) => match bytes.get(at.wrapping_add(1)) {
            Some(0x80..=0x9F) => Class::Drop(2),
            _ => Class::Keep,
        },
        Some(_) => Class::Drop(1),
        None => Class::Keep,
    }
}

/// The one function the host calls for every typed text and input-method commit.
///
/// A newline, carriage return or Tab anywhere makes it `Paste`, whatever else the text
/// holds. Otherwise every C0, DEL and C1 scalar is dropped and the rest kept in order,
/// untouched (no normalisation, no bidi handling). Total, linear, idempotent on its `Text`
/// output. Clean text allocates nothing and is returned borrowed; the first dropped scalar
/// allocates once, `text.len()` bytes at most, and clean runs are copied whole.
pub fn classify_typed_text(text: &str) -> TypedText<'_> {
    let bytes = text.as_bytes();
    let mut clean: Option<String> = None;
    // Start of the clean run not yet copied, and where the scan resumes.
    let mut run = 0usize;
    let mut at = 0usize;
    while let Some(hit) = next_special(bytes, at) {
        match classify_at(bytes, hit) {
            Class::Paste => return TypedText::Paste,
            Class::Keep => at = hit.wrapping_add(1),
            Class::Drop(width) => {
                let out = clean.get_or_insert_with(|| String::with_capacity(text.len()));
                out.push_str(text.get(run..hit).unwrap_or_default());
                run = hit.wrapping_add(width);
                at = run;
            }
        }
    }
    match clean {
        None => TypedText::Text(Cow::Borrowed(text)),
        Some(mut out) => {
            out.push_str(text.get(run..).unwrap_or_default());
            TypedText::Text(Cow::Owned(out))
        }
    }
}
