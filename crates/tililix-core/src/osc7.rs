//! OSC 7 working-directory reports, found in raw PTY output.
//!
//! libghostty-vt parses OSC 7 but drops it, so the PTY stream is scanned here
//! as well. The report is untrusted: any program, or `cat` of a crafted file,
//! can emit one. It is therefore length-capped, must name this host, must be
//! an absolute path without NUL, and is only ever used to pick an existing
//! directory for a new child's `chdir` — never passed through a shell.

use std::ffi::OsString;
use std::os::unix::ffi::OsStringExt;
use std::path::PathBuf;

/// Longest OSC 7 payload kept; a longer one is dropped whole, not truncated.
pub const MAX_PAYLOAD: usize = 4096;

const BEL: u8 = 0x07;
const ESC: u8 = 0x1b;
const CAN: u8 = 0x18;
const SUB: u8 = 0x1a;

/// What a valid OSC 7 tells the terminal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PwdReport {
    /// The shell is now in this absolute directory.
    Set(PathBuf),
    /// An empty report: the program no longer knows its directory.
    Clear,
}

/// Where the scanner is within an escape sequence.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum State {
    #[default]
    Ground,
    /// After `ESC`.
    Esc,
    /// After `ESC ]`.
    OscStart,
    /// After `ESC ] 7`.
    Osc7,
    /// Collecting the payload of `ESC ] 7 ;`.
    Payload,
    /// `ESC` inside the payload: `\` ends it, anything else aborts it.
    PayloadEsc,
    /// Inside some other OSC, skipped up to its terminator.
    OtherOsc,
    /// `ESC` inside another OSC.
    OtherOscEsc,
}

/// Streaming detector for `ESC ] 7 ; <payload> (BEL | ESC \)`.
///
/// State survives across [`Scanner::feed`] calls, so a sequence split over
/// several PTY reads is still found. Other OSCs are skipped; `CAN`/`SUB` or a
/// new `ESC` abort a sequence like a VT parser would; C0 controls inside the
/// payload are ignored.
#[derive(Debug, Default)]
pub struct Scanner {
    state: State,
    payload: Vec<u8>,
    overflow: bool,
}

impl Scanner {
    /// Scans `data` and returns the payload of the last OSC 7 it completed.
    ///
    /// Only the last one matters, since each report replaces the previous.
    pub fn feed(&mut self, data: &[u8]) -> Option<Vec<u8>> {
        let mut last = None;
        let mut i = 0;
        while i < data.len() {
            if self.state == State::Ground {
                // Fast path: plain output holds no escape at all.
                match data[i..].iter().position(|&b| b == ESC) {
                    Some(skip) => i += skip,
                    None => break,
                }
            }
            if let Some(payload) = self.step(data[i]) {
                last = Some(payload);
            }
            i += 1;
        }
        last
    }

    /// Advances by one byte; returns a payload when this byte terminated one.
    fn step(&mut self, b: u8) -> Option<Vec<u8>> {
        match self.state {
            State::Ground => self.state = if b == ESC { State::Esc } else { State::Ground },
            State::Esc => self.after_esc(b),
            State::OscStart => match b {
                b'7' => self.state = State::Osc7,
                _ => self.other_osc(b),
            },
            State::Osc7 => match b {
                b';' => {
                    self.payload.clear();
                    self.overflow = false;
                    self.state = State::Payload;
                }
                _ => self.other_osc(b),
            },
            State::Payload => match b {
                BEL => return self.finish(),
                ESC => self.state = State::PayloadEsc,
                CAN | SUB => self.abort(),
                c if c < 0x20 || c == 0x7f => {}
                _ if self.payload.len() >= MAX_PAYLOAD => self.overflow = true,
                _ => self.payload.push(b),
            },
            State::PayloadEsc => {
                if b == b'\\' {
                    return self.finish();
                }
                self.abort();
                self.after_esc(b);
            }
            State::OtherOsc => self.other_osc(b),
            State::OtherOscEsc => {
                if b == b'\\' {
                    self.state = State::Ground;
                } else {
                    self.after_esc(b);
                }
            }
        }
        None
    }

    /// The byte following an `ESC` that is not an OSC terminator.
    fn after_esc(&mut self, b: u8) {
        self.state = match b {
            b']' => State::OscStart,
            ESC => State::Esc,
            _ => State::Ground,
        };
    }

    /// A byte inside an OSC that is not ours.
    fn other_osc(&mut self, b: u8) {
        self.state = match b {
            BEL | CAN | SUB => State::Ground,
            ESC => State::OtherOscEsc,
            _ => State::OtherOsc,
        };
    }

    /// Ends the payload; an overlong one yields nothing.
    fn finish(&mut self) -> Option<Vec<u8>> {
        let overflow = self.overflow;
        self.abort();
        let payload = std::mem::take(&mut self.payload);
        (!overflow).then_some(payload)
    }

    /// Drops the sequence in progress.
    fn abort(&mut self) {
        self.state = State::Ground;
        self.overflow = false;
    }
}

/// Interprets an OSC 7 payload, as Ghostty does, for a shell on `local_hostname`.
///
/// Accepts `file://HOST/path` (percent-decoded; query and fragment dropped)
/// and `kitty-shell-cwd://HOST/path` (raw path). HOST must be empty,
/// `localhost` or `local_hostname` (ASCII case-insensitive). `None` means
/// "ignore": unknown scheme, remote host, bad percent-encoding, relative path
/// or NUL. Paths are bytes, so non-UTF-8 directories survive.
pub fn parse(url: &[u8], local_hostname: &str) -> Option<PwdReport> {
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
    use proptest::prelude::*;
    use std::os::unix::ffi::OsStrExt;

    fn scan_all(chunks: &[&[u8]]) -> Vec<Vec<u8>> {
        let mut s = Scanner::default();
        chunks.iter().filter_map(|c| s.feed(c)).collect()
    }

    #[test]
    fn finds_bel_and_st_terminated_reports() {
        assert_eq!(
            scan_all(&[b"a\x1b]7;file://h/x\x07b"]),
            vec![b"file://h/x".to_vec()]
        );
        assert_eq!(
            scan_all(&[b"\x1b]7;file://h/y\x1b\\"]),
            vec![b"file://h/y".to_vec()]
        );
    }

    #[test]
    fn a_report_split_at_every_byte_boundary_is_found() {
        let seq = b"ls\r\n\x1b]7;file://localhost/tmp/a%20b\x1b\\$ ";
        for cut in 0..=seq.len() {
            let (a, b) = seq.split_at(cut);
            assert_eq!(
                scan_all(&[a, b]),
                vec![b"file://localhost/tmp/a%20b".to_vec()],
                "cut at {cut}"
            );
        }
        let mut s = Scanner::default();
        let found: Vec<_> = seq.iter().filter_map(|b| s.feed(&[*b])).collect();
        assert_eq!(found, vec![b"file://localhost/tmp/a%20b".to_vec()]);
    }

    #[test]
    fn other_oscs_are_skipped_and_the_last_report_wins() {
        let data = b"\x1b]0;title 7;x\x07\x1b]8;;http://e\x1b\\link\x1b]8;;\x1b\\\
                     \x1b]7;file:///one\x07\x1b]70;nope\x07\x1b]7;file:///two\x07";
        let mut s = Scanner::default();
        assert_eq!(s.feed(data), Some(b"file:///two".to_vec()));
        assert_eq!(s.feed(b"plain"), None);
    }

    #[test]
    fn overlong_and_aborted_reports_are_dropped() {
        let mut long = b"\x1b]7;file:///".to_vec();
        long.extend(std::iter::repeat_n(b'a', MAX_PAYLOAD));
        long.push(BEL);
        assert_eq!(scan_all(&[&long]), Vec::<Vec<u8>>::new());
        // The scanner recovers for the next report.
        assert_eq!(
            scan_all(&[&long, b"\x1b]7;file:///ok\x07"]),
            vec![b"file:///ok".to_vec()]
        );
        assert!(scan_all(&[b"\x1b]7;file:///x\x18\x07"]).is_empty());
        // A new escape aborts the payload and is itself parsed.
        assert_eq!(
            scan_all(&[b"\x1b]7;file:///x\x1b]7;file:///y\x07"]),
            vec![b"file:///y".to_vec()]
        );
    }

    #[test]
    fn controls_inside_the_payload_are_ignored() {
        assert_eq!(
            scan_all(&[b"\x1b]7;file:///a\x00\r\nb\x07"]),
            vec![b"file:///ab".to_vec()]
        );
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(300))]

        #[test]
        fn arbitrary_bytes_never_panic_or_exceed_the_cap(
            chunks in prop::collection::vec(prop::collection::vec(any::<u8>(), 0..256), 0..16)
        ) {
            let mut s = Scanner::default();
            for c in &chunks {
                if let Some(p) = s.feed(c) {
                    prop_assert!(p.len() <= MAX_PAYLOAD);
                    let _ = parse(&p, "host");
                }
            }
        }

        #[test]
        fn escape_heavy_input_never_panics(
            data in prop::collection::vec(
                prop::sample::select(vec![ESC, b']', b'7', b';', BEL, b'\\', CAN, b'a', b'/']),
                0..512,
            )
        ) {
            let mut s = Scanner::default();
            let _ = s.feed(&data);
        }
    }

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
    fn an_empty_report_clears() {
        assert_eq!(parse(b"", "myhost"), Some(PwdReport::Clear));
    }
}
