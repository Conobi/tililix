//! URL detection for terminal screen text.
//!
//! Provides regex-based URL detection that identifies clickable URLs in
//! terminal output. Supports `http://`, `https://`, `ftp://`, `file://`
//! schemes and bare `www.`-prefixed domains. Trailing punctuation that
//! commonly appears after pasted URLs is stripped automatically.

use std::sync::LazyLock;

use regex::Regex;

/// A single URL match within a line of text.
#[derive(Debug, Clone, PartialEq)]
pub struct UrlMatch {
    /// Byte offset of the match start in the source text.
    pub start: usize,
    /// Byte offset of the match end (exclusive) in the source text.
    pub end: usize,
    /// The matched URL string (with trailing punctuation stripped).
    pub url: String,
}

/// Compiled regex for URL detection.
///
/// Matches URLs starting with `http://`, `https://`, `ftp://`, `file://`,
/// or bare `www.`-prefixed domains. Compiled once via [`LazyLock`] so the
/// cost is paid only on first use.
static URL_REGEX: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)(?:https?://|ftp://|file://)\S+|(?i)www\.\S+")
        .expect("URL regex should compile")
});

/// Characters to strip from the end of a matched URL.
///
/// These often appear in natural prose right after a URL but are not
/// semantically part of the address (e.g. "Visit https://example.com.").
const TRAILING_PUNCT: &[char] = &['.', ',', ';', ':', '!', '?', ')', ']', '}', '>', '"', '\''];

/// Detect URLs in the given text.
///
/// Returns a vector of [`UrlMatch`] values sorted by their position in
/// the input. Trailing punctuation characters (`.` `,` `;` `)` `]` etc.)
/// are stripped from each match.
///
/// # Examples
///
/// ```
/// use tililix_gtk::url_detector::detect_urls;
///
/// let matches = detect_urls("Visit https://example.com for info.");
/// assert_eq!(matches.len(), 1);
/// assert_eq!(matches[0].url, "https://example.com");
/// ```
pub fn detect_urls(text: &str) -> Vec<UrlMatch> {
    URL_REGEX
        .find_iter(text)
        .map(|m| {
            let raw = m.as_str();
            let trimmed = raw.trim_end_matches(TRAILING_PUNCT);
            let trimmed_len = trimmed.len();
            UrlMatch {
                start: m.start(),
                end: m.start() + trimmed_len,
                url: trimmed.to_string(),
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_https_url() {
        let matches = detect_urls("Visit https://example.com for info.");
        assert_eq!(matches.len(), 1);
        assert_eq!(matches[0].url, "https://example.com");
        assert_eq!(matches[0].start, 6);
        assert_eq!(matches[0].end, 25);
    }

    #[test]
    fn detects_http_url() {
        let matches = detect_urls("Go to http://test.org/page?q=1 now.");
        assert_eq!(matches.len(), 1);
        assert_eq!(matches[0].url, "http://test.org/page?q=1");
    }

    #[test]
    fn detects_ftp_url() {
        let matches = detect_urls("Download from ftp://files.example.com/pub");
        assert_eq!(matches.len(), 1);
        assert_eq!(matches[0].url, "ftp://files.example.com/pub");
    }

    #[test]
    fn detects_file_url() {
        let matches = detect_urls("Open file:///tmp/doc.txt please");
        assert_eq!(matches.len(), 1);
        assert_eq!(matches[0].url, "file:///tmp/doc.txt");
    }

    #[test]
    fn detects_www_prefix() {
        let matches = detect_urls("Check www.example.com for details.");
        assert_eq!(matches.len(), 1);
        assert_eq!(matches[0].url, "www.example.com");
    }

    #[test]
    fn strips_trailing_punctuation() {
        let matches = detect_urls("See https://example.com).");
        assert_eq!(matches.len(), 1);
        assert_eq!(matches[0].url, "https://example.com");
    }

    #[test]
    fn detects_multiple_urls() {
        let matches = detect_urls("https://a.com and https://b.com here");
        assert_eq!(matches.len(), 2);
        assert_eq!(matches[0].url, "https://a.com");
        assert_eq!(matches[1].url, "https://b.com");
    }

    #[test]
    fn no_urls_in_plain_text() {
        let matches = detect_urls("Hello, world! No URLs here.");
        assert!(matches.is_empty());
    }

    #[test]
    fn case_insensitive_scheme() {
        let matches = detect_urls("HTTPS://EXAMPLE.COM is valid");
        assert_eq!(matches.len(), 1);
        assert_eq!(matches[0].url, "HTTPS://EXAMPLE.COM");
    }

    #[test]
    fn strips_trailing_bracket() {
        let matches = detect_urls("[https://example.com]");
        assert_eq!(matches.len(), 1);
        assert_eq!(matches[0].url, "https://example.com");
    }
}
