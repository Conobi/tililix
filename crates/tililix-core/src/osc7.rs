//! OSC 7 / OSC 9;9 working-directory reports, validated.
//!
//! libghostty-vt parses the sequences and reports the raw payload
//! (`tililix_vt::TerminalEvent::PwdReported`). The payload is untrusted: any
//! program, or `cat` of a crafted file, can emit one. [`parse`] therefore
//! rejects possibly truncated payloads, requires this host, an absolute path
//! and no NUL. The result is only ever used to pick an existing directory for
//! a new child's `chdir`, never passed through a shell.

use std::ffi::OsString;
use std::os::unix::ffi::OsStringExt;
use std::path::PathBuf;

/// Payloads this long or longer are rejected: libghostty-vt truncates OSC 7
/// at this length, so one may be cut short.
pub const MAX_PAYLOAD: usize = 4096;

/// What a valid OSC 7 tells the terminal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PwdReport {
    /// The shell is now in this absolute directory.
    Set(PathBuf),
    /// An empty report: the program no longer knows its directory.
    Clear,
}

/// Interprets an OSC 7 payload, as Ghostty does, for a shell on `local_hostname`.
///
/// Accepts `file://HOST/path` (percent-decoded; query and fragment dropped)
/// and `kitty-shell-cwd://HOST/path` (raw path). HOST must be empty,
/// `localhost` or `local_hostname` (ASCII case-insensitive). `None` means
/// "ignore": payloads of [`MAX_PAYLOAD`] bytes or more, unknown scheme, remote
/// host, bad percent-encoding, relative path or NUL. Paths are bytes, so
/// non-UTF-8 directories survive.
pub fn parse(url: &[u8], local_hostname: &str) -> Option<PwdReport> {
    if url.len() >= MAX_PAYLOAD {
        return None;
    }
    if url.is_empty() {
        return Some(PwdReport::Clear);
    }
    let sep = find(url, b"://")?;
    let (scheme, rest) = (&url[..sep], &url[sep + 3..]);
    let raw = if scheme.eq_ignore_ascii_case(b"kitty-shell-cwd") {
        true
    } else if scheme.eq_ignore_ascii_case(b"file") {
        false
    } else {
        return None;
    };
    let slash = rest.iter().position(|&b| b == b'/')?;
    let (host, path) = (&rest[..slash], &rest[slash..]);
    if !is_local(host, local_hostname) {
        return None;
    }
    let path = if raw {
        path.to_vec()
    } else {
        let end = path
            .iter()
            .position(|&b| b == b'?' || b == b'#')
            .unwrap_or(path.len());
        percent_decode(&path[..end])?
    };
    if path.first() != Some(&b'/') || path.contains(&0) {
        return None;
    }
    Some(PwdReport::Set(PathBuf::from(OsString::from_vec(path))))
}

/// Whether an OSC 7 host names this machine.
fn is_local(host: &[u8], local_hostname: &str) -> bool {
    host.is_empty()
        || host.eq_ignore_ascii_case(b"localhost")
        || (!local_hostname.is_empty() && host.eq_ignore_ascii_case(local_hostname.as_bytes()))
}

/// Index of the first occurrence of `needle` in `hay`.
fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).position(|w| w == needle)
}

/// Decodes `%XX` escapes; `None` on a truncated or non-hex escape.
fn percent_decode(s: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(s.len());
    let mut i = 0;
    while i < s.len() {
        if s[i] == b'%' {
            let hi = hex(*s.get(i + 1)?)?;
            let lo = hex(*s.get(i + 2)?)?;
            out.push(hi << 4 | lo);
            i += 3;
        } else {
            out.push(s[i]);
            i += 1;
        }
    }
    Some(out)
}

/// Value of one hex digit.
fn hex(b: u8) -> Option<u8> {
    char::from(b).to_digit(16).map(|d| d as u8)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::ffi::OsStrExt;

    fn set(path: &[u8]) -> Option<PwdReport> {
        Some(PwdReport::Set(PathBuf::from(std::ffi::OsStr::from_bytes(
            path,
        ))))
    }

    #[test]
    fn file_urls_are_percent_decoded_for_local_hosts() {
        assert_eq!(parse(b"file://myhost/p%20q", "myhost"), set(b"/p q"));
        assert_eq!(parse(b"file://MyHost/p", "myhost"), set(b"/p"));
        assert_eq!(parse(b"file://localhost/tmp", "myhost"), set(b"/tmp"));
        assert_eq!(parse(b"file:///tmp", "myhost"), set(b"/tmp"));
        assert_eq!(parse(b"file:///a%3Fb?q#f", ""), set(b"/a?b"));
        assert_eq!(parse(b"file:///caf%C3%A9%FF", ""), set(b"/caf\xc3\xa9\xff"));
    }

    #[test]
    fn kitty_shell_cwd_paths_are_raw() {
        assert_eq!(
            parse(b"kitty-shell-cwd://myhost/a%20b c?d", "myhost"),
            set(b"/a%20b c?d")
        );
    }

    #[test]
    fn remote_and_malformed_reports_are_ignored() {
        assert_eq!(parse(b"file://other/tmp", "myhost"), None);
        assert_eq!(parse(b"file://myhost:22/tmp", "myhost"), None);
        assert_eq!(parse(b"file://user@myhost/tmp", "myhost"), None);
        assert_eq!(parse(b"file://other/tmp", ""), None);
        assert_eq!(parse(b"http://localhost/tmp", "myhost"), None);
        assert_eq!(parse(b"/tmp", "myhost"), None);
        assert_eq!(parse(b"file://localhost", "myhost"), None);
        assert_eq!(parse(b"kitty-shell-cwd://localhost", "myhost"), None);
        assert_eq!(parse(b"file://localhost/a%2", "myhost"), None);
        assert_eq!(parse(b"file://localhost/a%zz", "myhost"), None);
        assert_eq!(parse(b"file://localhost/a%00b", "myhost"), None);
    }

    #[test]
    fn relative_paths_are_rejected() {
        assert_eq!(parse(b"file:relative", ""), None);
        assert_eq!(parse(b"kitty-shell-cwd:relative", ""), None);
    }

    #[test]
    fn payloads_at_the_cap_are_rejected_as_possibly_truncated() {
        let mut url = b"file:///".to_vec();
        url.resize(MAX_PAYLOAD - 1, b'a');
        assert!(matches!(parse(&url, ""), Some(PwdReport::Set(_))));
        url.push(b'a');
        assert_eq!(parse(&url, ""), None);
    }

    #[test]
    fn an_empty_report_clears() {
        assert_eq!(parse(b"", "myhost"), Some(PwdReport::Clear));
    }
}
