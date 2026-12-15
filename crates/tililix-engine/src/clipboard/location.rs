//! Which clipboard an OSC 52 or OSC 5522 sequence names.

/// The clipboard a request names: the letter after `52;`, or `loc=` of OSC 5522.
///
/// Reads keep the whole value because the answer echoes its letter; writes only need the
/// [`ClipboardTarget`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ClipboardLocation {
    /// `c`, and every unknown letter.
    Standard,
    /// `s`.
    Selection,
    /// `p`.
    Primary,
}

impl ClipboardLocation {
    /// The OSC 52 selection letter an answer echoes.
    pub const fn letter(self) -> u8 {
        match self {
            ClipboardLocation::Standard => b'c',
            ClipboardLocation::Selection => b's',
            ClipboardLocation::Primary => b'p',
        }
    }

    /// The location a header's first byte names; any other byte reads as the clipboard, as
    /// libghostty does.
    pub const fn from_letter(byte: u8) -> ClipboardLocation {
        match byte {
            b's' => ClipboardLocation::Selection,
            b'p' => ClipboardLocation::Primary,
            _ => ClipboardLocation::Standard,
        }
    }

    /// The system selection a write lands in: `s` and `p` share the primary selection.
    pub const fn target(self) -> ClipboardTarget {
        match self {
            ClipboardLocation::Standard => ClipboardTarget::Clipboard,
            ClipboardLocation::Selection | ClipboardLocation::Primary => ClipboardTarget::Primary,
        }
    }
}

/// A system selection the host owns.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ClipboardTarget {
    /// The regular clipboard.
    Clipboard,
    /// The primary selection.
    Primary,
}
