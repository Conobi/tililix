//! OSC 0/2 titles, OSC 7 working directory, OSC 8 hyperlinks.

use super::decode;
use crate::parser::action::{Action, Link};
use crate::parser::registry::{Decoded, Skip};

fn link<'a>(id: Option<&'a str>, uri: &'a str) -> Decoded<'a> {
    Ok(Action::Hyperlink(Some(Link { id, uri })))
}

#[test]
fn title_is_utf8_or_malformed() {
    assert_eq!(decode(0, b"hello"), Ok(Action::Title("hello")));
    assert_eq!(
        decode(2, "h\u{e9}llo".as_bytes()),
        Ok(Action::Title("h\u{e9}llo"))
    );
    for bad in [&b"\xff"[..], b"ok\xc3", b"\xc0\x80", b"\xed\xa0\x80"] {
        assert_eq!(decode(0, bad), Err(Skip::Malformed), "{bad:?}");
        assert_eq!(decode(2, bad), Err(Skip::Malformed), "{bad:?}");
    }
}

#[test]
fn an_empty_title_clears() {
    // The event cannot tell `OSC 0 BEL` from `OSC 0 ; BEL`; both clear (accepted difference from libghostty, which ignores the first).
    assert_eq!(decode(0, b""), Ok(Action::Title("")));
    assert_eq!(decode(2, b""), Ok(Action::Title("")));
}

#[test]
fn title_cut_never_splits_a_scalar() {
    // A 4-byte scalar starting just before, at and after byte 1024.
    for start in 1019..=1026usize {
        let text = format!("{}\u{1F600}bbbb", "a".repeat(start));
        let want = if start + 4 <= 1024 {
            1024
        } else if start <= 1024 {
            start
        } else {
            1024
        };
        let Ok(Action::Title(t)) = decode(0, text.as_bytes()) else {
            panic!("start {start}: no title");
        };
        assert_eq!(t.len(), want, "start {start}");
        assert!(text.starts_with(t));
    }
    // 2- and 3-byte scalars straddling the cut.
    let two = format!("{}\u{e9}\u{e9}", "a".repeat(1023));
    assert!(matches!(decode(0, two.as_bytes()), Ok(Action::Title(t)) if t.len() == 1023));
    let three = format!("{}\u{20ac}", "a".repeat(1023));
    assert!(matches!(decode(0, three.as_bytes()), Ok(Action::Title(t)) if t.len() == 1023));
}

#[test]
fn title_of_exactly_1024_bytes_is_kept() {
    let full = "a".repeat(1024);
    assert_eq!(decode(0, full.as_bytes()), Ok(Action::Title(full.as_str())));
    let over = "a".repeat(1025);
    assert!(matches!(decode(0, over.as_bytes()), Ok(Action::Title(t)) if t.len() == 1024));
    let wide = "\u{e9}".repeat(1024); // 2048 bytes, the parser's budget
    assert!(matches!(decode(0, wide.as_bytes()), Ok(Action::Title(t)) if t.len() == 1024));
}

#[test]
fn pwd_is_raw() {
    assert_eq!(decode(7, b"file:///tmp"), Ok(Action::Pwd(b"file:///tmp")));
    assert_eq!(decode(7, b"\xff\xfe"), Ok(Action::Pwd(b"\xff\xfe")));
    assert_eq!(decode(7, b""), Ok(Action::Pwd(b"")));
    assert_eq!(
        decode(7, b"file://evil/../../etc"),
        Ok(Action::Pwd(b"file://evil/../../etc"))
    );
}

#[test]
fn hyperlink_forms() {
    assert_eq!(decode(8, b";https://a.test"), link(None, "https://a.test"));
    assert_eq!(
        decode(8, b"id=x;https://a.test"),
        link(Some("x"), "https://a.test")
    );
    assert_eq!(decode(8, b"id=x:foo=bar;u"), link(Some("x"), "u"));
    assert_eq!(decode(8, b"foo=bar:id=x;u"), link(Some("x"), "u"));
    assert_eq!(decode(8, b"id=;u"), link(None, "u"));
    assert_eq!(decode(8, b"id=a:id=b;u"), link(Some("b"), "u")); // last wins
    assert_eq!(decode(8, b"bad:id=x;u"), link(None, "u")); // a key without `=` stops the scan
    assert_eq!(decode(8, b";a/b;c=d"), link(None, "a/b;c=d")); // only the first `;` splits
    assert_eq!(decode(8, b";"), Ok(Action::Hyperlink(None)));
    assert_eq!(decode(8, b"id=x;"), Err(Skip::Malformed)); // an id cannot end a link
    assert_eq!(decode(8, b""), Err(Skip::Malformed));
    assert_eq!(decode(8, b"id=x"), Err(Skip::Malformed));
}

#[test]
fn hyperlink_utf8() {
    assert_eq!(decode(8, b";\xff"), Err(Skip::Malformed));
    assert_eq!(decode(8, b"id=\xff;u"), Err(Skip::Malformed));
    assert_eq!(
        decode(8, "id=\u{e9};\u{e9}".as_bytes()),
        link(Some("\u{e9}"), "\u{e9}")
    );
}

#[test]
fn hyperlink_uri_and_params_bounds() {
    let uri = |n: usize| format!(";{}", "u".repeat(n));
    let at = uri(8192);
    assert!(
        matches!(decode(8, at.as_bytes()), Ok(Action::Hyperlink(Some(l))) if l.uri.len() == 8192)
    );
    let over = uri(8193);
    assert_eq!(decode(8, over.as_bytes()), Err(Skip::Malformed));
    let params = |n: usize| format!("id={};u", "x".repeat(n));
    let at = params(509); // 512 bytes of parameters
    assert!(
        matches!(decode(8, at.as_bytes()), Ok(Action::Hyperlink(Some(l))) if l.id.map(str::len) == Some(509))
    );
    let over = params(510);
    assert_eq!(decode(8, over.as_bytes()), Err(Skip::Malformed));
}
