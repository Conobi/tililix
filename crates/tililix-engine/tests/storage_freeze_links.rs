//! Hyperlinks without an id stay distinct links through a freeze.

mod batch_support;
use batch_support::*;
use tililix_engine::storage::{Style, Tables};

fn linked(t: &mut Tables, id: Option<&str>) -> Style {
    Style {
        link: t.intern_link(id, "https://same.example/").expect("link"),
        ..Style::default()
    }
}

/// Catches: two adjacent OSC 8 links with no id and the same URI merging into one run when frozen
/// (the block deduplicated them by `(id, uri)`); on screen they are two links.
#[test]
fn adjacent_id_less_links_with_one_uri_freeze_as_two_links() {
    let (mut s, mut t) = world(3, 20);
    let (a, b) = (linked(&mut t, None), linked(&mut t, None));
    let (a, b) = (t.intern_style(a), t.intern_style(b));
    s.grid_mut().put_ascii(0, 0, b"aaa", a, NONE);
    s.grid_mut().put_ascii(0, 3, b"bbb", b, NONE);
    scroll(&mut s, &t, 3);
    s.settle(&t);
    let l = lines(&s);
    let runs = &l[0].runs;
    assert_eq!(runs.len(), 2, "one run per link: {runs:?}");
    assert_eq!((runs[0].start, runs[1].start), (0, 3));
    assert!(runs.iter().all(|r| r.link.is_some()));
}

/// The same two links with an id are one link, as the id says.
#[test]
fn adjacent_links_sharing_an_id_and_uri_freeze_as_one_link() {
    let (mut s, mut t) = world(3, 20);
    let (a, b) = (linked(&mut t, Some("k")), linked(&mut t, Some("k")));
    let (a, b) = (t.intern_style(a), t.intern_style(b));
    assert_eq!(a, b, "one id, one uri: one style");
    s.grid_mut().put_ascii(0, 0, b"aaabbb", a, NONE);
    scroll(&mut s, &t, 3);
    s.settle(&t);
    assert_eq!(lines(&s)[0].runs.len(), 1);
}
