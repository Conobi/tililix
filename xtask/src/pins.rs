//! The Unicode files the generator and the tests download, each with the sha256 it must have.
//!
//! The hashes are the revisions the Ghostty oracle was built from (header dates 2026-01-09 and
//! 2026-06-12); a different live file fails the download and the pin wins.

/// One downloadable file.
pub struct Pin {
    /// File name inside the cache directory.
    pub name: &'static str,
    /// Fixed https URL; never taken from the command line.
    pub url: &'static str,
    /// Lower-case hex sha256 the bytes must have.
    pub sha256: &'static str,
}

/// `emoji-variation-sequences.txt` of Unicode 18.0.0: the input of `refresh-emoji-vs`.
pub const EMOJI_VARIATION_SEQUENCES: Pin = Pin {
    name: "emoji-variation-sequences-18.0.0.txt",
    url: "https://www.unicode.org/Public/18.0.0/ucd/emoji/emoji-variation-sequences.txt",
    sha256: "ff1707564aa1f1b2fcf4ec92d609d4cb26940bc0d4dcf07f5328ad6879e84da3",
};

/// `GraphemeBreakTest.txt` of Unicode 18.0.0: the input of the long break-step test.
pub const GRAPHEME_BREAK_TEST: Pin = Pin {
    name: "GraphemeBreakTest-18.0.0.txt",
    url: "https://www.unicode.org/Public/18.0.0/ucd/auxiliary/GraphemeBreakTest.txt",
    sha256: "b0cf047ee94485bbdc846de2b902f5f8a815f6b674f9d04223cddadd91c9df31",
};

/// Text-style code points in the pinned `emoji-variation-sequences.txt`: a second sanity check.
pub const EMOJI_VS_CODE_POINTS: usize = 371;

/// Ranges those code points merge into.
pub const EMOJI_VS_RANGES: usize = 183;
