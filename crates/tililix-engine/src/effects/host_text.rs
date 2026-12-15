//! Text the embedder configures and replies may carry.

/// Longest `HostText`, in bytes.
pub const HOST_TEXT_MAX: usize = 64;

/// Why a string is not valid `HostText`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HostTextError {
    /// Empty where at least one byte is required.
    Empty,
    /// Longer than [`HOST_TEXT_MAX`].
    TooLong,
    /// A byte outside printable ASCII (0x20 to 0x7E).
    NotPrintableAscii,
}

/// Printable ASCII, at most 64 bytes, built from configuration and never from a request: the one
/// kind of free text a reply may carry (XTVERSION, answerback), so no escape can reach the pty.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HostText(String);

fn check(text: &str) -> Result<(), HostTextError> {
    if text.len() > HOST_TEXT_MAX {
        return Err(HostTextError::TooLong);
    }
    if !text.bytes().all(|b| (0x20..=0x7e).contains(&b)) {
        return Err(HostTextError::NotPrintableAscii);
    }
    Ok(())
}

impl HostText {
    /// One to 64 printable ASCII bytes.
    pub fn new(text: &str) -> Result<HostText, HostTextError> {
        check(text)?;
        if text.is_empty() {
            return Err(HostTextError::Empty);
        }
        Ok(HostText(text.to_owned()))
    }

    /// Like [`HostText::new`] but empty is allowed (the answerback's default).
    pub fn new_or_empty(text: &str) -> Result<HostText, HostTextError> {
        check(text)?;
        Ok(HostText(text.to_owned()))
    }

    /// The text.
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Whether it is empty.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}
