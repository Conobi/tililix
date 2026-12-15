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

/// The one function the host calls for every typed text and input-method commit.
///
/// A newline, carriage return or Tab anywhere makes it `Paste`, whatever else the text
/// holds. Otherwise every C0, DEL and C1 scalar is dropped and the rest kept in order,
/// untouched (no normalisation, no bidi handling). Total, one pass, no allocation when the
/// text is clean, and idempotent on its `Text` output.
pub fn classify_typed_text(text: &str) -> TypedText<'_> {
    let mut dirty = false;
    for c in text.chars() {
        if matches!(c, '\n' | '\r' | '\t') {
            return TypedText::Paste;
        }
        dirty |= is_control_scalar(c);
    }
    if !dirty {
        return TypedText::Text(Cow::Borrowed(text));
    }
    let mut clean = String::with_capacity(text.len());
    clean.extend(text.chars().filter(|c| !is_control_scalar(*c)));
    TypedText::Text(Cow::Owned(clean))
}
