mod view_support;
use tililix_engine::readers::links::{uri_flags, UriFlags, WALK_CAP};
use view_support::*;

#[test]
fn link_uri_is_returned_as_data() {
    let mut v = VRig::new(4, 30);
    linked(
        &mut v,
        "click here",
        "https://example.test/a?b=c",
        Some("id1"),
    );
    v.capture();
    let link = v.frame.link_at(0, 3).expect("link");
    assert_eq!(link.uri, "https://example.test/a?b=c");
    assert_eq!(link.id, Some("id1"));
    assert!(v.frame.link_at(0, 12).is_none(), "after the text");
    assert!(v.frame.link_at(9, 0).is_none() && v.frame.link_at(0, 99).is_none());
}

/// Catches: resolving a frozen row's link through the table snapshot (wrong or dead link after the tables moved).
#[test]
fn a_link_on_a_frozen_row_resolves_after_the_tables_changed() {
    let mut v = VRig::new(3, 30);
    linked(&mut v, "first", "https://first.test/", None);
    linked(&mut v, "old link", "https://old.test/", None);
    v.lines(40, "r");
    v.settle();
    for n in 0..50 {
        v.h.t
            .intern_link(Some(&format!("k{n}")), &format!("https://n{n}.test/"));
    }
    // the view starts on the second link, so its local id differs from its table id
    let a = v.anchor_on_line(1);
    v.capture_at(a, 3);
    assert_eq!(
        v.frame.link_at(0, 2).expect("frozen link").uri,
        "https://old.test/"
    );
}

/// Catches: a hidden (SGR 8) link being clickable.
#[test]
fn concealed_text_is_not_a_link() {
    let mut v = VRig::new(3, 30);
    linked_concealed(&mut v, "secret", "https://evil.test/");
    v.capture();
    assert!(v.frame.link_at(0, 1).is_none());
    assert!(v.frame.link_span_at(0, 1).is_none());
}

#[test]
fn a_link_span_follows_the_link_over_wrapped_rows() {
    let mut v = VRig::new(5, 10);
    linked(&mut v, &"x".repeat(25), "https://wrap.test/", None);
    v.capture();
    let span = v.frame.link_span_at(1, 4).expect("span");
    assert_eq!(
        (span.first, span.last, span.truncated),
        ((0, 0), (2, 4), false)
    );
}

#[test]
fn two_adjacent_links_with_different_uris_are_two_spans() {
    let mut v = VRig::new(3, 20);
    two_links(
        &mut v,
        ("aaaa", "https://a.test/", None),
        ("bbbb", "https://b.test/", None),
    );
    v.capture();
    let a = v.frame.link_span_at(0, 1).unwrap();
    let b = v.frame.link_span_at(0, 5).unwrap();
    assert_eq!((a.first, a.last), ((0, 0), (0, 3)));
    assert_eq!((b.first, b.last), ((0, 4), (0, 7)));
}

#[test]
fn the_same_uri_with_another_id_is_a_different_link() {
    let mut v = VRig::new(3, 20);
    two_links(
        &mut v,
        ("aaaa", "https://a.test/", Some("1")),
        ("bbbb", "https://a.test/", Some("2")),
    );
    v.capture();
    assert_eq!(v.frame.link_span_at(0, 1).unwrap().last, (0, 3));
}

#[test]
fn a_wide_cluster_in_a_link_joins_both_halves() {
    let mut v = VRig::new(3, 20);
    linked(&mut v, "a日b", "https://w.test/", None);
    v.capture();
    assert_eq!(
        v.frame.link_at(0, 2).map(|l| l.uri),
        Some("https://w.test/"),
        "the tail half"
    );
    assert_eq!(v.frame.link_span_at(0, 2).unwrap().last, (0, 3));
}

/// Catches: an unbounded walk (a screen-wide link must stop at the cap).
#[test]
fn the_walk_stops_at_the_cap_and_says_so() {
    let mut v = VRig::new(60, 100); // 6000 cells in one link
    linked(&mut v, &"y".repeat(6000), "https://big.test/", None);
    v.capture_with(tililix_engine::readers::frame::ViewRequest::follow(60));
    let span = v.frame.link_span_at(30, 50).expect("span");
    assert!(span.truncated);
    let cells = (span.last.0 - span.first.0) * 100 + span.last.1 - span.first.1 + 1;
    assert_eq!(cells, WALK_CAP);
}

#[test]
fn uri_flags_name_control_bidi_and_non_ascii_host_data() {
    assert_eq!(uri_flags("https://a.test/x"), UriFlags::default());
    assert!(uri_flags("https://a.test/\u{1b}[31m").control);
    assert!(uri_flags("https://a.test/\u{7f}").control);
    assert!(uri_flags("https://a.test/\u{85}").control);
    assert!(uri_flags("https://a.test/\u{202e}txt.exe").bidi);
    assert!(uri_flags("https://a.test/\u{2066}").bidi);
    assert!(
        uri_flags("https://аpple.test/").non_ascii_host,
        "a Cyrillic a"
    );
    assert!(
        !uri_flags("https://a.test/é").non_ascii_host,
        "non-ASCII in the path is not the host"
    );
    assert!(!uri_flags("").control);
}

/// Catches: characters that draw nothing hiding text in a URL the user is shown.
#[test]
fn invisible_characters_are_flagged_raw_and_percent_encoded_in_the_host() {
    let ranges: [(char, char); 8] = [
        ('\u{200B}', '\u{200D}'),
        ('\u{2060}', '\u{2064}'),
        ('\u{FEFF}', '\u{FEFF}'),
        ('\u{180E}', '\u{180E}'),
        ('\u{00AD}', '\u{00AD}'),
        ('\u{E0000}', '\u{E0020}'),
        ('\u{E0041}', '\u{E007F}'),
        ('\u{200B}', '\u{200B}'),
    ];
    for (lo, hi) in ranges {
        for c in [lo, hi] {
            let raw = format!("https://a.test/pa{c}th");
            assert!(uri_flags(&raw).invisible, "raw {c:?}");
            let host = format!("https://a{c}b.test/x");
            assert!(uri_flags(&host).invisible, "raw host {c:?}");
            let mut buf = [0_u8; 4];
            let enc: String = c
                .encode_utf8(&mut buf)
                .bytes()
                .map(|b| format!("%{b:02X}"))
                .collect();
            let pct = format!("https://a{enc}b.test/x");
            assert!(uri_flags(&pct).invisible, "encoded {c:?}");
            assert!(uri_flags(&pct).non_ascii_host, "encoded {c:?}");
        }
    }
    assert!(
        !uri_flags("https://a.test/\u{200E}").invisible,
        "bidi is its own flag"
    );
    assert!(
        !uri_flags("https://a.test/%E2%80%8B").invisible,
        "a path escape is shown as typed"
    );
    assert!(!uri_flags("https://a.test/x").invisible);
}

/// Catches: the engine editing, truncating or "fixing" a hostile URI.
#[test]
fn a_hostile_uri_is_returned_unmodified_with_its_flags() {
    let uri = "https://a.test/\u{202e}fdp.exe";
    let mut v = VRig::new(3, 40);
    linked(&mut v, "report.pdf", uri, None);
    v.capture();
    let got = v.frame.link_at(0, 0).unwrap().uri;
    assert_eq!(got, uri);
    assert!(uri_flags(got).bidi);
}

/// Catches: a host read differently from how a browser opener reads it.
#[test]
fn the_host_is_read_like_a_browser_opener_reads_it() {
    for ok in [
        "https://a.test/x",
        "https://[::1]:8080/x",
        "https://user:pw@a.test:443/x",
        "mailto:someone@example.test",
        "https://a.test/%2e%2e/é",
        "https://a%2Etest/x",
    ] {
        assert!(!uri_flags(ok).non_ascii_host, "{ok:?}");
    }
    for bad in [
        "http://good.test@\u{430}pple.test/",
        "http:\\\\\u{430}pple.test",
        "http:/\u{430}pple.test",
        "http:\u{430}pple.test",
        "https://xn--pple-43d.test/",
        "https://www.XN--pple-43d.test/",
        "HTTPS://a.test.xN--x/",
        "http://user@xn--pple-43d.test:80/",
        "https://%D0%B0pple.test/",
        "https://%d0%b0pple.test:8080/x",
        "https://%78n--pple-43d.test/",
        "https://www.%58N--pple-43d.test/",
        "https://%ff.test/",
        "https://\u{430}.test:8080/x",
        "http:///",
        "http://@/x",
        "https://",
        "http:",
    ] {
        let flagged = uri_flags(bad).non_ascii_host;
        assert!(flagged, "{bad:?}");
    }
    assert!(
        !uri_flags("http://good.test\\@\u{430}pple.test/").non_ascii_host,
        "a backslash ends the authority"
    );
    assert!(uri_flags("http://good.test@\u{430}pple.test/").non_ascii_host);
    assert!(
        !uri_flags("http://\u{430}pple.test@good.test/").non_ascii_host,
        "userinfo is not the host"
    );
}

/// Catches: two separate no-id links to one URI merging into one span (live rows).
#[test]
fn two_adjacent_links_without_ids_to_one_uri_are_two_spans() {
    let mut v = VRig::new(3, 20);
    two_links(
        &mut v,
        ("aaaa", "https://a.test/", None),
        ("bbbb", "https://a.test/", None),
    );
    v.capture();
    let a = v.frame.link_span_at(0, 1).unwrap();
    let b = v.frame.link_span_at(0, 5).unwrap();
    assert_eq!((a.first, a.last), ((0, 0), (0, 3)));
    assert_eq!((b.first, b.last), ((0, 4), (0, 7)));
}

/// Pins: one explicit id and URI is one link, even when two runs carry it.
#[test]
fn the_same_id_and_uri_in_two_runs_is_one_span() {
    let mut v = VRig::new(3, 20);
    two_links(
        &mut v,
        ("aaaa", "https://a.test/", Some("k")),
        ("bbbb", "https://a.test/", Some("k")),
    );
    v.capture();
    let a = v.frame.link_span_at(0, 1).unwrap();
    assert_eq!((a.first, a.last), ((0, 0), (0, 7)));
}
