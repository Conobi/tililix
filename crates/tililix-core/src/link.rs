//! Link targets (OSC 8 URIs and URLs found in the text) as Tililix shows and
//! opens them: how a target splits for display, and what opening one does,
//! decided from the target alone. Targets are untrusted program output. One
//! WHATWG parse (the `url` crate, as browsers parse) decides both what the
//! pill shows and what is opened, so the host shown is the host reached.
//! GTK-free.

use std::borrow::Cow;
use std::ffi::OsString;
use std::os::unix::ffi::OsStringExt;
use std::path::PathBuf;

use url::Url;

/// How the link pill shows a target.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DisplayParts<'a> {
    /// `scheme://host[:port]` from the parse: the host in ASCII (punycode
    /// for domains), the port only when not the scheme's default, never the
    /// userinfo. `None` when the target does not parse or names no host
    /// (`mailto:`, `data:`, `file:///x`).
    pub origin: Option<String>,
    /// The parse found a user name or password before the host.
    pub has_userinfo: bool,
    /// The raw target, minus the origin when the target starts with exactly
    /// that text and has no userinfo. Raw: escape it before showing it.
    pub rest: &'a str,
}

impl DisplayParts<'_> {
    /// The origin as the pill labels it: `…@` before the host when there is
    /// userinfo, so the label always ends with the host (and port).
    pub fn origin_label(&self) -> Option<String> {
        let origin = self.origin.as_deref()?;
        if !self.has_userinfo {
            return Some(origin.to_owned());
        }
        let (scheme, host) = origin.split_once("://")?;
        Some(format!("{scheme}://…@{host}"))
    }
}

/// `target` split for display. The origin comes from the WHATWG parse, not
/// from the raw text, so slashes, backslashes, tabs, encoded dots, long
/// userinfo or a non-default spelling of the port cannot make the pill show
/// another host than the one a browser opens.
pub fn display_parts(target: &str) -> DisplayParts<'_> {
    let unsplit = DisplayParts {
        origin: None,
        has_userinfo: false,
        rest: target,
    };
    let Some(url) = parse(target) else {
        return unsplit;
    };
    let Some(host) = url.host_str().filter(|h| !h.is_empty()) else {
        return unsplit;
    };
    let origin = match url.port() {
        Some(port) => format!("{}://{host}:{port}", url.scheme()),
        None => format!("{}://{host}", url.scheme()),
    };
    let has_userinfo = !url.username().is_empty() || url.password().is_some();
    let rest = match target.strip_prefix(origin.as_str()) {
        Some(rest) if !has_userinfo => rest,
        _ => target,
    };
    DisplayParts {
        origin: Some(origin),
        has_userinfo,
        rest,
    }
}

/// The WHATWG parse of `target`, as a browser reads it.
fn parse(target: &str) -> Option<Url> {
    Url::parse(target).ok()
}

/// What opening a link does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LinkAction {
    /// `http`, `https`, or `mailto` without an attachment, with nothing
    /// `xdg-open` could misread: the parse's serialization, handed to
    /// `xdg-open`, never the raw text.
    XdgOpen(String),
    /// A file on this machine: never `xdg-open` (which can run `.desktop`
    /// files and scripts); the user is asked, then GIO's default handler.
    LocalFile(PathBuf),
    /// A `file:` link naming another machine: shown, never opened.
    ForeignFile { host: String },
    /// Another scheme (lowercase), no scheme (`None`), a target that does not
    /// parse (`uri: None`, nothing to open), a web or mail target `xdg-open`
    /// could misread, or a `mailto` that attaches a file: the user is asked
    /// first. `uri` is the parse's serialization, what Open would launch.
    Ask {
        scheme: Option<String>,
        uri: Option<String>,
        attachment: bool,
    },
    /// A `file:` link naming no absolute local path (relative, no path, bad
    /// escape, NUL, or no parse): nothing opens.
    Refused,
}

/// What opening `target` does, for a machine named `host_name` (empty when
/// unknown). Schemes match case-insensitively.
pub fn classify(target: &str, host_name: &str) -> LinkAction {
    let Some(url) = parse(target) else {
        let scheme = split_scheme(target).map(|(s, _)| s.to_ascii_lowercase());
        if scheme.as_deref() == Some("file") {
            return LinkAction::Refused;
        }
        return LinkAction::Ask {
            scheme,
            uri: None,
            attachment: false,
        };
    };
    let uri = url.as_str();
    let ask = |attachment| LinkAction::Ask {
        scheme: Some(url.scheme().to_owned()),
        uri: Some(uri.to_owned()),
        attachment,
    };
    match url.scheme() {
        "http" | "https" if misreadable(target) => ask(false),
        "http" | "https" => LinkAction::XdgOpen(uri.to_owned()),
        "mailto" if mail_attaches(target, uri) => ask(true),
        "mailto" if misreadable(target) => ask(false),
        "mailto" => LinkAction::XdgOpen(uri.to_owned()),
        "file" => file_action(target, &url, host_name),
        _ => ask(false),
    }
}

/// What Open opens and Copy Link Address copies for `target`: the parse's
/// serialization, or the raw target when it does not parse.
pub fn normalized(target: &str) -> Cow<'_, str> {
    match parse(target) {
        Some(url) => Cow::Owned(url.into()),
        None => Cow::Borrowed(target),
    }
}

/// What a log line may say about `target`: its scheme (lowercase, at most
/// 32 characters), or `unknown`. Targets can carry tokens and credentials
/// (query, userinfo, mail body, file path), so logs never hold more.
pub fn scheme_for_log(target: &str) -> String {
    let scheme = match parse(target) {
        Some(url) => url.scheme().to_owned(),
        None => split_scheme(target)
            .map_or_else(|| "unknown".to_owned(), |(s, _)| s.to_ascii_lowercase()),
    };
    scheme.chars().take(32).collect()
}

/// What a regex URL opens: `https://` added before a bare `www.` (any case).
pub fn regex_target(url: &str) -> Cow<'_, str> {
    if url.get(..4).is_some_and(|p| p.eq_ignore_ascii_case("www.")) {
        Cow::Owned(format!("https://{url}"))
    } else {
        Cow::Borrowed(url)
    }
}

/// Whether the raw `target` holds ASCII whitespace, a control character or a
/// backslash: the parse drops or rewrites those, so the user is asked rather
/// than trusting the raw text to read as the parse.
fn misreadable(target: &str) -> bool {
    target
        .chars()
        .any(|c| c.is_ascii_whitespace() || c.is_control() || c == '\\')
}

/// Whether a `mailto:` link names a parameter `attach` or `attachment`, in
/// the raw text or in the parse's serialization (which drops tabs and line
/// feeds).
fn mail_attaches(target: &str, uri: &str) -> bool {
    let raw = split_scheme(target).map_or("", |(_, rest)| rest);
    attaches(raw) || attaches(uri.get("mailto:".len()..).unwrap_or_default())
}

/// Whether a `mailto:` body names a parameter `attach` or `attachment`. The
/// body is percent-decoded once first, so an encoded separator cannot hide a
/// parameter; then every `?`, `&` and `;` after the first `?` starts one, its
/// name ends at the first `=`, and surrounding whitespace and case are
/// ignored.
fn attaches(rest: &str) -> bool {
    let decoded = decode_lossy(rest.as_bytes());
    let Some(query) = decoded.iter().position(|&b| b == b'?') else {
        return false;
    };
    decoded[query + 1..]
        .split(|&b| matches!(b, b'?' | b'&' | b';'))
        .any(|param| {
            let name = param
                .split(|&b| b == b'=')
                .next()
                .unwrap_or_default()
                .trim_ascii();
            name.eq_ignore_ascii_case(b"attach") || name.eq_ignore_ascii_case(b"attachment")
        })
}

/// `%XX` decoded; a `%` not followed by two hex digits is kept as it is.
fn decode_lossy(s: &[u8]) -> Vec<u8> {
    let hex = |b: Option<&u8>| b.and_then(|&b| char::from(b).to_digit(16));
    let mut out = Vec::with_capacity(s.len());
    let mut i = 0;
    while i < s.len() {
        match (s[i], hex(s.get(i + 1)), hex(s.get(i + 2))) {
            (b'%', Some(hi), Some(lo)) => {
                // Two hex digits: at most 0xFF.
                out.push((hi * 16 + lo) as u8);
                i += 3;
            }
            (b, _, _) => {
                out.push(b);
                i += 1;
            }
        }
    }
    out
}

/// A parsed `file:` link. The raw text must be `file:/path`, `file:///path`
/// or `file://host/path` (the parse would also accept `file:x` as `/x`); the
/// host and the path, query and fragment stripped, come from the parse, and
/// the path is strictly decoded (a bad escape or a NUL refuses it).
fn file_action(target: &str, url: &Url, host_name: &str) -> LinkAction {
    let shaped = split_scheme(target).is_some_and(|(_, rest)| match rest.strip_prefix("//") {
        Some(authority) => authority.contains('/'),
        None => rest.starts_with('/'),
    });
    if !shaped {
        return LinkAction::Refused;
    }
    let host = url.host_str().unwrap_or_default();
    if !crate::osc7::is_local(host.as_bytes(), host_name) {
        return LinkAction::ForeignFile {
            host: host.to_owned(),
        };
    }
    match crate::osc7::percent_decode(url.path().as_bytes()) {
        Some(bytes) if bytes.first() == Some(&b'/') && !bytes.contains(&0) => {
            LinkAction::LocalFile(PathBuf::from(OsString::from_vec(bytes)))
        }
        _ => LinkAction::Refused,
    }
}

/// `(scheme, rest after the ':')` when `target` starts with an RFC 3986
/// scheme: a letter, then letters, digits, `+`, `-` or `.`.
fn split_scheme(target: &str) -> Option<(&str, &str)> {
    let colon = target.find(':')?;
    let scheme = &target[..colon];
    let mut chars = scheme.chars();
    let well_formed = chars.next().is_some_and(|c| c.is_ascii_alphabetic())
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'));
    well_formed.then(|| (scheme, &target[colon + 1..]))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsString;
    use std::os::unix::ffi::OsStringExt;
    use std::path::PathBuf;

    fn parts(target: &str) -> (Option<String>, bool, &str) {
        let p = display_parts(target);
        (p.origin_label(), p.has_userinfo, p.rest)
    }

    #[test]
    fn a_plain_target_splits_after_its_origin() {
        assert_eq!(
            parts("https://a.example/x?y#z"),
            (Some("https://a.example".into()), false, "/x?y#z")
        );
        assert_eq!(
            parts("https://a.example"),
            (Some("https://a.example".into()), false, "")
        );
        assert_eq!(
            parts("http://[::1]:8080/x"),
            (Some("http://[::1]:8080".into()), false, "/x")
        );
        assert_eq!(
            parts("https://a.example:443/x"),
            (Some("https://a.example".into()), false, ":443/x"),
            "a default port is not part of the origin"
        );
        assert_eq!(
            parts("ssh://host.example:22/x"),
            (Some("ssh://host.example:22".into()), false, "/x")
        );
        assert_eq!(
            parts("file://server/x"),
            (Some("file://server".into()), false, "/x")
        );
    }

    /// Targets with no host, or that do not parse, show raw and whole.
    #[test]
    fn a_target_without_a_host_is_shown_whole() {
        for target in [
            "mailto:a@b.example?subject=x",
            "data:text/html,<b>",
            "javascript:alert(1)",
            "file:///tmp/x",
            "no scheme/x",
            "https://",
            "https://a b.example/",
            "https://a\u{202E}b.example/x",
            "",
        ] {
            assert_eq!(parts(target), (None, false, target), "{target:?}");
        }
    }

    /// The origin's host is the parse's, in ASCII; a target written
    /// differently keeps its raw text whole in `rest`.
    #[test]
    fn the_origin_is_the_parsed_host() {
        assert_eq!(
            parts("HTTPS://A.Example/x"),
            (
                Some("https://a.example".into()),
                false,
                "HTTPS://A.Example/x"
            )
        );
        assert_eq!(
            parts("https://例え.jp/x"),
            (
                Some("https://xn--r8jz45g.jp".into()),
                false,
                "https://例え.jp/x"
            )
        );
        assert_eq!(
            parts("https://ex%41mple.com/%2e%2e"),
            (
                Some("https://example.com".into()),
                false,
                "https://ex%41mple.com/%2e%2e"
            )
        );
    }

    /// The spoofs: each target reaches `evil.example` under WHATWG rules (a
    /// browser's), and the origin the pill shows ends with that host.
    fn spoofs() -> Vec<(String, &'static str, bool)> {
        let a = "A".repeat(200);
        let b = "B".repeat(200);
        let zeros = "0".repeat(200);
        vec![
            (
                format!("https:/good.example{a}@evil.example/{b}good.example/login"),
                "evil.example",
                true,
            ),
            (
                format!("https:///good.example{a}@evil.example/{b}"),
                "evil.example",
                true,
            ),
            ("HTTP:/evil.example/".to_owned(), "evil.example", false),
            (
                format!("https://good.example{a}@evil.example:{zeros}443/"),
                "evil.example",
                true,
            ),
            (
                "https://evil.example....../".to_owned(),
                "evil.example......",
                false,
            ),
            ("https://evil%2Eexample/".to_owned(), "evil.example", false),
            (
                "https://evil.example\\@good.example/".to_owned(),
                "evil.example",
                false,
            ),
            ("https:/\\evil.example".to_owned(), "evil.example", false),
            (
                format!("https:\\\\good.example{a}@evil.example/{b}"),
                "evil.example",
                true,
            ),
            ("https:/\t/evil.example".to_owned(), "evil.example", false),
            (
                format!(" https://good.example{a}@evil.example/{b}"),
                "evil.example",
                true,
            ),
            (
                format!("\u{1}https://good.example{a}@evil.example/{b}"),
                "evil.example",
                true,
            ),
            (
                "https://accounts.good.example\u{2044}signin\u{2044}x.evil.example/".to_owned(),
                "accounts.good.xn--examplesigninx-mu3hg.evil.example",
                false,
            ),
            (
                "https://accounts.good.example\u{2215}signin\u{2215}x.evil.example/".to_owned(),
                "accounts.good.xn--examplesigninx-wj9hga.evil.example",
                false,
            ),
        ]
    }

    /// Adversary: no spelling of a target makes the pill show another host
    /// than the one a browser opens; userinfo is never shown but marked, and
    /// the raw target stays whole beside the origin (or continues it).
    #[test]
    fn spoofed_targets_show_the_host_a_browser_opens() {
        for (target, host, userinfo) in spoofs() {
            let p = display_parts(&target);
            let label = p.origin_label().expect("an origin");
            assert!(
                label.ends_with(&format!("//{host}")) || label.ends_with(&format!("@{host}")),
                "{target:?}: {label}"
            );
            assert!(host.contains("evil.example"));
            assert_eq!(
                parse(&target).and_then(|u| u.host_str().map(str::to_owned)),
                Some(host.to_owned()),
                "{target:?}"
            );
            assert_eq!(p.has_userinfo, userinfo, "{target:?}");
            assert_eq!(label.contains("…@"), userinfo, "{target:?}: {label}");
            let origin = p.origin.as_deref().unwrap_or_default();
            assert!(
                p.rest == target || format!("{origin}{}", p.rest) == target,
                "the raw target stays whole: {target:?}"
            );
        }
    }

    /// This machine's host name in the tests.
    const HOST: &str = "MyBox";

    fn ask(scheme: Option<&str>, uri: Option<&str>, attachment: bool) -> LinkAction {
        LinkAction::Ask {
            scheme: scheme.map(str::to_owned),
            uri: uri.map(str::to_owned),
            attachment,
        }
    }

    fn local(path: &str) -> LinkAction {
        LinkAction::LocalFile(PathBuf::from(path))
    }

    fn foreign(host: &str) -> LinkAction {
        LinkAction::ForeignFile {
            host: host.to_owned(),
        }
    }

    fn xdg(uri: &str) -> LinkAction {
        LinkAction::XdgOpen(uri.to_owned())
    }

    #[test]
    fn web_and_mail_links_go_to_xdg_open_whatever_the_case() {
        for (target, uri) in [
            ("http://a.example/", "http://a.example/"),
            ("HTTPS://a.example/", "https://a.example/"),
            ("hTtPs://A.example/x?y#z", "https://a.example/x?y#z"),
            ("https://a.example", "https://a.example/"),
            ("mailto:me@a.example", "mailto:me@a.example"),
            (
                "MAILTO:me@a.example?subject=hi&body=attach",
                "mailto:me@a.example?subject=hi&body=attach",
            ),
        ] {
            assert_eq!(classify(target, HOST), xdg(uri), "{target}");
        }
    }

    /// Adversary: anything that is not a well-formed URL with a scheme
    /// Tililix opens by itself asks; one that does not parse has nothing to
    /// open.
    #[test]
    fn other_schemes_and_no_scheme_ask_first() {
        assert_eq!(
            classify("vscode://file/x", HOST),
            ask(Some("vscode"), Some("vscode://file/x"), false)
        );
        assert_eq!(
            classify("SSH://host", HOST),
            ask(Some("ssh"), Some("ssh://host"), false)
        );
        assert_eq!(
            classify("ftp://a.example/", HOST),
            ask(Some("ftp"), Some("ftp://a.example/"), false)
        );
        assert_eq!(
            classify("javascript:alert(1)", HOST),
            ask(Some("javascript"), Some("javascript:alert(1)"), false)
        );
        assert_eq!(
            classify("data:text/html,<script>", HOST),
            ask(Some("data"), Some("data:text/html,<script>"), false)
        );
        for target in [
            "",
            "a.example/x",
            "1http://x",
            "-x:y",
            ":nothing",
            "/etc/passwd",
            "ht tp://x",
        ] {
            assert_eq!(classify(target, HOST), ask(None, None, false), "{target:?}");
        }
        for (target, scheme) in [
            ("https://", "https"),
            ("http://[::1/", "http"),
            ("https://a b/", "https"),
        ] {
            assert_eq!(
                classify(target, HOST),
                ask(Some(scheme), None, false),
                "{target:?}"
            );
        }
    }

    /// Adversary: a web or mail target whose raw text the parse rewrites asks
    /// first, offering only the parsed form.
    #[test]
    fn a_target_xdg_open_could_misread_asks_first() {
        for (target, scheme, uri) in [
            ("https://a.example/ x", "https", "https://a.example/%20x"),
            ("https://a.example/\tx", "https", "https://a.example/x"),
            (
                "http://a.example\\@evil.example/",
                "http",
                "http://a.example/@evil.example/",
            ),
            (
                "https://a.example/\u{7}x",
                "https",
                "https://a.example/%07x",
            ),
            (
                "https://a.example/\u{85}",
                "https",
                "https://a.example/%C2%85",
            ),
            (" https://a.example/", "https", "https://a.example/"),
            ("mailto:a@b.example\n", "mailto", "mailto:a@b.example"),
        ] {
            assert_eq!(
                classify(target, HOST),
                ask(Some(scheme), Some(uri), false),
                "{target:?}"
            );
        }
    }

    /// Adversary: an attachment cannot hide behind case, percent-encoding (of
    /// the name or of a separator), another separator, a fragment, whitespace
    /// or a tab the parse drops.
    #[test]
    fn a_mail_link_that_attaches_a_file_asks_first() {
        for target in [
            "mailto:a@b?attach=/etc/passwd",
            "mailto:a@b?subject=x&ATTACHMENT=~/.ssh/id_ed25519",
            "mailto:a@b?%61ttach=/x",
            "mailto:a@b?attach%6Dent=/x",
            "mailto:a@b?attach%3D/x",
            "mailto:a@b%3Fattach=/x",
            "mailto:a@b?s=1%26attach=/x",
            "mailto:a@b?subject=x;attach=/x",
            "mailto:a@b?subject=x?attach=/x",
            "mailto:a@b?subject=a#&attach=/x",
            "mailto:a@b?%20attach%20=/x",
            "mailto:a@b?at\ttach=/x",
            "MailTo:a@b?Attach",
        ] {
            assert!(
                matches!(
                    classify(target, HOST),
                    LinkAction::Ask { scheme: Some(ref s), uri: Some(_), attachment: true } if s == "mailto"
                ),
                "{target:?}"
            );
        }
        for target in [
            "mailto:attach@b",
            "mailto:a@b?subject=attach",
            "mailto:a@b?attachments=/x",
            "mailto:a@b?%2561ttach=/x",
        ] {
            assert_eq!(classify(target, HOST), xdg(target), "{target}");
        }
    }

    #[test]
    fn local_file_links_are_decoded_absolute_paths() {
        for (target, path) in [
            ("file:///tmp/x.desktop", "/tmp/x.desktop"),
            ("file://localhost/tmp/x", "/tmp/x"),
            ("FILE://LocalHost/tmp/x", "/tmp/x"),
            ("file://mybox/tmp/x", "/tmp/x"),
            ("file://MYBOX/tmp/x", "/tmp/x"),
            ("file:/tmp/x", "/tmp/x"),
            ("file:///tmp/a%20b", "/tmp/a b"),
            ("file:///tmp/a b", "/tmp/a b"),
            ("file:///tmp%2Fx", "/tmp/x"),
            ("file:///src/main.rs#L10", "/src/main.rs"),
            ("file:///tmp/x?query#frag", "/tmp/x"),
            ("file:///tmp/a%23b", "/tmp/a#b"),
            ("file:///tmp/../etc/x", "/etc/x"),
        ] {
            assert_eq!(classify(target, HOST), local(path), "{target}");
        }
        assert_eq!(
            classify("file:///tmp/%FF", HOST),
            LinkAction::LocalFile(PathBuf::from(OsString::from_vec(b"/tmp/\xff".to_vec()))),
            "a non-UTF-8 name survives"
        );
    }

    #[test]
    fn a_file_on_another_host_is_never_local() {
        assert_eq!(classify("file://server/tmp/x", HOST), foreign("server"));
        assert_eq!(
            classify("file://mybox.evil/tmp/x", HOST),
            foreign("mybox.evil")
        );
        assert_eq!(classify("file://localhost./x", HOST), foreign("localhost."));
        assert_eq!(classify("file://[::1]/x", HOST), foreign("[::1]"));
        assert_eq!(
            classify("file://mybox/x", ""),
            foreign("mybox"),
            "no host name known"
        );
    }

    /// Adversary: relative paths, missing paths, bad escapes, NUL bytes and
    /// file links that do not parse (a port, a user part) open nothing.
    #[test]
    fn malformed_file_links_open_nothing() {
        for target in [
            "file:tmp/x",
            "file:%2Ftmp%2Fx",
            "file:",
            "file://localhost",
            "file:///tmp/x%00.txt",
            "file:///%00",
            "file:///tmp/%0",
            "file:///tmp/%zz",
            "file://localhost:22/x",
            "file://me@mybox/x",
            " file:///tmp/x",
        ] {
            assert_eq!(classify(target, HOST), LinkAction::Refused, "{target:?}");
        }
    }

    #[test]
    fn a_bare_www_url_opens_as_https() {
        assert_eq!(regex_target("www.a.example/x"), "https://www.a.example/x");
        assert_eq!(regex_target("WWW.a.example"), "https://WWW.a.example");
        assert_eq!(
            regex_target("https://www.a.example"),
            "https://www.a.example"
        );
        assert_eq!(regex_target("ww"), "ww");
        assert_eq!(regex_target("wwwé.x"), "wwwé.x", "no char boundary at 4");
        assert_eq!(
            classify(&regex_target("WWW.A.example/x"), HOST),
            xdg("https://www.a.example/x")
        );
    }

    /// Adversary: a log line names the scheme and nothing a target can carry.
    #[test]
    fn a_log_names_only_the_scheme() {
        for (target, scheme) in [
            ("https://user:secret@a.example/?token=secret", "https"),
            ("MAILTO:a@b?body=secret", "mailto"),
            ("file:///srv/secret.txt", "file"),
            ("https://", "https"),
            ("secret token", "unknown"),
            ("vscode://secret", "vscode"),
        ] {
            assert_eq!(scheme_for_log(target), scheme, "{target:?}");
        }
        let long = format!("{}:x", "a".repeat(100));
        assert_eq!(scheme_for_log(&long).len(), 32);
    }

    #[test]
    fn the_normalized_target_is_the_parse_or_the_raw_text() {
        assert_eq!(normalized("HTTPS://A.example"), "https://a.example/");
        assert_eq!(normalized("not a url"), "not a url");
    }

    /// Adversary: every spoof opens (or offers) the parse's serialization,
    /// whose host is the one the pill shows.
    #[test]
    fn a_spoofed_target_opens_the_host_the_pill_shows() {
        for (target, host, _) in spoofs() {
            let opened = match classify(&target, HOST) {
                LinkAction::XdgOpen(uri) => uri,
                LinkAction::Ask { uri: Some(uri), .. } => uri,
                other => panic!("{target:?}: {other:?}"),
            };
            assert_eq!(opened, normalized(&target), "{target:?}");
            let reached = Url::parse(&opened).expect("a serialization parses");
            assert_eq!(reached.host_str(), Some(host), "{target:?}");
            let label = display_parts(&target).origin_label().expect("an origin");
            assert!(label.ends_with(host), "{target:?}: {label}");
        }
    }
}
