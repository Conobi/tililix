//! Link targets (OSC 8 URIs and URLs found in the text) as Tililix shows and
//! opens them. Targets are untrusted program output. One WHATWG parse (the
//! `url` crate, as browsers parse) decides what the pill shows, so the host
//! shown is the host a browser would reach. GTK-free.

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

#[cfg(test)]
mod tests {
    use super::*;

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
}
