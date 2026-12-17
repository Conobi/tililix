//! Flags on a link's target that a UI should show before it opens the link.

/// Why a URI should not be shown or opened without a second look. The engine returns the URI
/// unchanged; these flags are data for the UI.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct UriFlags {
    /// A C0, DEL or C1 control character.
    pub control: bool,
    /// A bidirectional formatting character.
    pub bidi: bool,
    /// A character that draws nothing (zero-width, soft hyphen, tag block) in the URI or its
    /// percent-decoded host.
    pub invisible: bool,
    /// A non-ASCII or punycode host (after its `%XX` escapes are decoded), or a special-scheme URI
    /// without a readable host.
    pub non_ascii_host: bool,
}

fn is_control(c: char) -> bool {
    c < ' ' || ('\u{7f}'..='\u{9f}').contains(&c)
}

fn is_bidi(c: char) -> bool {
    matches!(
        c,
        '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}' | '\u{200E}' | '\u{200F}' | '\u{061C}'
    )
}

fn is_invisible(c: char) -> bool {
    matches!(
        c,
        '\u{200B}'..='\u{200D}'
            | '\u{2060}'..='\u{2064}'
            | '\u{FEFF}'
            | '\u{180E}'
            | '\u{00AD}'
            | '\u{E0000}'..='\u{E007F}'
    )
}

/// Schemes a browser reads with an authority section even when the slashes are wrong.
const SPECIAL: [&str; 6] = ["http", "https", "ftp", "ws", "wss", "file"];

/// The host as a browser opener reads it, or `None` when the URI has no authority.
///
/// Special schemes skip any run of `/` and `\` after `scheme:`; the authority ends at `/`, `\`,
/// `?` or `#`; userinfo (up to the last `@`) and a `:port` are dropped, `[...]` kept whole.
fn host_of(uri: &str) -> (Option<&str>, bool) {
    let Some((scheme, rest)) = uri.split_once(':') else {
        return (None, false);
    };
    let special = SPECIAL.iter().any(|s| scheme.eq_ignore_ascii_case(s));
    let rest = if special {
        rest.trim_start_matches(['/', '\\'])
    } else if let Some(r) = rest.strip_prefix("//") {
        r
    } else {
        return (None, false);
    };
    let end = rest.find(['/', '\\', '?', '#']).unwrap_or(rest.len());
    let authority = rest.get(..end).unwrap_or("");
    let host = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
    let host = if host.starts_with('[') {
        host.find(']').and_then(|i| host.get(..=i)).unwrap_or(host)
    } else {
        host.split(':').next().unwrap_or(host)
    };
    (Some(host), special)
}

/// The host with its `%XX` escapes decoded, as a browser reads it before it maps the name; a
/// malformed escape stays as written. Bytes that are not UTF-8 become U+FFFD, which is
/// non-ASCII, so they are flagged too.
fn percent_decoded(host: &str) -> String {
    let bytes = host.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while let Some(&b) = bytes.get(i) {
        let hex = |at: usize| bytes.get(at).and_then(|&c| char::from(c).to_digit(16));
        match (b, hex(i.saturating_add(1)), hex(i.saturating_add(2))) {
            (b'%', Some(hi), Some(lo)) => {
                out.push(u8::try_from(hi.saturating_mul(16).saturating_add(lo)).unwrap_or(0));
                i = i.saturating_add(3);
            }
            _ => {
                out.push(b);
                i = i.saturating_add(1);
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// A host label that starts with `xn--` is punycode: it may hide a look-alike.
fn is_punycode(host: &str) -> bool {
    host.split('.')
        .any(|l| l.get(..4).is_some_and(|p| p.eq_ignore_ascii_case("xn--")))
}

/// The flags of `uri`. A special-scheme URI with no readable host is flagged too: fail closed.
pub fn uri_flags(uri: &str) -> UriFlags {
    let (mut non_ascii_host, mut invisible) = (false, uri.chars().any(is_invisible));
    if let (Some(h), special) = host_of(uri) {
        let decoded = percent_decoded(h);
        non_ascii_host = !h.is_ascii()
            || !decoded.is_ascii()
            || is_punycode(&decoded)
            || (special && h.is_empty());
        invisible |= decoded.chars().any(is_invisible);
    }
    UriFlags {
        control: uri.chars().any(is_control),
        bidi: uri.chars().any(is_bidi),
        invisible,
        non_ascii_host,
    }
}
