//! A line is never cut for the palette: one logical line with thousands of styles stays one stored line,
//! read back whole live, stored, through copy and across a resize.

mod copy_support;
mod selection_support;

use copy_support::*;
use selection_support::Pane;
use tililix_engine::storage::block::LineFlags;
use tililix_engine::storage::{Color, FrozenLine};

/// `n` cells, each with its own foreground; the style of cell `i` is `rgb(i)`.
fn rgb(i: usize) -> (u8, u8, u8) {
    ((i & 255) as u8, ((i >> 8) & 255) as u8, 7)
}

fn coloured(range: std::ops::Range<usize>) -> String {
    let mut out = String::new();
    for i in range {
        let (r, g, b) = rgb(i);
        out.push_str(&format!("\x1b[38;2;{r};{g};{b}m{}", letter(i)));
    }
    out.push_str("\x1b[0m");
    out
}

fn letter(i: usize) -> char {
    char::from(b'a' + (i % 26) as u8)
}

fn plain(range: std::ops::Range<usize>) -> String {
    range.map(letter).collect()
}

/// Every stored line with text, oldest first.
fn stored(p: &Pane) -> Vec<FrozenLine> {
    let f = p.screen().frozen();
    let mut out = Vec::new();
    let mut id = f.first_line();
    while id < f.frozen_end() {
        let l = f.line(id).expect("in range").expect("decodes");
        if !l.text.trim_end().is_empty() {
            out.push(l);
        }
        id = id.saturating_add(1);
    }
    out
}

fn assert_whole(l: &FrozenLine, n: usize) {
    assert!(!l.flags.has(LineFlags::CONTINUES), "stored as a piece");
    assert_eq!(l.text.trim_end(), plain(0..n));
    assert_eq!(l.runs.len(), n);
    for (i, r) in l.runs.iter().enumerate() {
        let (a, b, c) = rgb(i);
        assert_eq!(r.start as usize, i);
        assert_eq!(r.style.fg, Color::Rgb(a, b, c), "cell {i}");
    }
}

fn push_into_history(p: &mut Pane) {
    p.lines(40, "t");
    p.settle();
}

#[test]
fn a_line_with_more_styles_than_the_palette_cap_is_one_stored_line() {
    let mut p = Pane::new(24, 80);
    p.feed(&coloured(0..6000));
    p.feed("\r\n");
    push_into_history(&mut p);
    let lines = stored(&p);
    assert_whole(&lines[0], 6000);
    assert_eq!(lines[1].text.trim_end(), "t0", "the next line follows it");
}

#[test]
fn the_open_line_is_whole_while_it_still_grows() {
    let mut p = Pane::new(24, 80);
    p.feed(&coloured(0..8000)); // 100 rows: the first 76 are history, the line is still open
    p.settle();
    let f = p.screen().frozen();
    let open = f.open_line().expect("the line is open");
    assert!(open.cells >= 4096, "{} cells frozen so far", open.cells);
    assert!(!open.flags.has(LineFlags::CONTINUES));
    assert!(open.runs.len() >= 4096);
    assert!(p.screen().frozen().frozen_end() == p.screen().frozen().first_line());
    p.feed("\r\n");
    push_into_history(&mut p);
    assert_whole(&stored(&p)[0], 8000);
}

#[test]
fn copy_returns_the_whole_line() {
    let mut p = Pane::new(24, 80);
    p.feed(&coloured(0..6000));
    p.feed("\r\n");
    push_into_history(&mut p);
    select(&mut p, (0, 0), (0, 5999));
    assert_eq!(
        copy_text(&mut p).unwrap().as_deref(),
        Some(plain(0..6000).as_str())
    );
}

#[test]
fn a_resize_that_reflows_the_line_keeps_it_whole() {
    let mut p = Pane::new(24, 80);
    p.feed(&coloured(0..6000));
    p.rig.resize(24, 50).expect("resize");
    p.feed(&coloured(6000..6100));
    p.rig.resize(30, 120).expect("resize");
    p.feed("\r\n");
    push_into_history(&mut p);
    let lines = stored(&p);
    assert!(!lines[0].flags.has(LineFlags::CONTINUES));
    assert_eq!(lines[0].text.trim_end(), plain(0..6100));
    assert_eq!(lines[0].runs.len(), 6100);
}

/// The cap meets a line end in every way a line can end or begin; no line is ever stored as a piece.
fn lines_around_the_cap(head: &str, tail: &str, want: &[&str]) {
    let mut p = Pane::new(24, 80);
    p.feed(head);
    p.feed("\r\n");
    p.feed(tail);
    p.feed("\r\n");
    push_into_history(&mut p);
    let lines = stored(&p);
    for l in &lines {
        assert!(!l.flags.has(LineFlags::CONTINUES), "{:?}", l.text);
    }
    for (l, w) in lines.iter().zip(want) {
        assert!(
            l.text.trim_end() == *w,
            "stored {} bytes, wanted {}",
            l.text.trim_end().len(),
            w.len()
        );
    }
}

#[test]
fn the_cap_reached_on_the_last_cell_of_a_line() {
    lines_around_the_cap(
        &coloured(0..4096),
        &coloured(0..5),
        &[&plain(0..4096), "abcde"],
    );
}

#[test]
fn the_cap_reached_on_the_first_cell_of_the_next_line() {
    lines_around_the_cap(
        &coloured(0..4095),
        &coloured(4095..4100),
        &[&plain(0..4095), &plain(4095..4100)],
    );
}

#[test]
fn the_cap_reached_with_a_link() {
    let link = "\x1b]8;;https://example.org\x1b\\";
    let end = "\x1b]8;;\x1b\\";
    lines_around_the_cap(
        &format!("{}{link}{}{end}", coloured(0..4095), coloured(4095..4110)),
        &coloured(0..3),
        &[&plain(0..4110), "abc"],
    );
}

#[test]
fn the_cap_reached_with_a_mark() {
    let mark = "\x1b]133;B\x1b\\";
    lines_around_the_cap(
        &format!("{}{mark}{}", coloured(0..4095), coloured(4095..4110)),
        &coloured(0..3),
        &[&plain(0..4110), "abc"],
    );
}

#[test]
fn the_cap_reached_with_a_wide_cell() {
    let wide = "\x1b[38;2;1;2;3m\u{4e16}\x1b[0m";
    lines_around_the_cap(
        &format!("{}{wide}{}", coloured(0..4095), coloured(4097..4100)),
        &coloured(0..3),
        &[
            &format!("{}\u{4e16}{}", plain(0..4095), plain(4097..4100)),
            "abc",
        ],
    );
}

#[test]
fn many_short_lines_still_seal_blocks_at_the_cap() {
    let mut p = Pane::new(24, 80);
    for i in 0..3000 {
        p.feed(&coloured(i * 20..i * 20 + 20));
        p.feed("\r\n");
    }
    p.settle();
    let blocks = p.screen().frozen().blocks().count();
    assert!(
        (14..=40).contains(&blocks),
        "{blocks} blocks for 60,000 distinct styles"
    );
}
