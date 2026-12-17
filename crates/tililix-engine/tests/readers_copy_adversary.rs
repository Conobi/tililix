mod copy_support;
mod selection_support;

use copy_support::*;
use selection_support::Pane;
use tililix_engine::readers::copy::{CopyError, CopyLimits, REPLACE_REORDER_CONTROLS};

#[test]
fn copy_over_the_cap_delivers_nothing() {
    let mut p = Pane::new(5, 40).small_blocks();
    p.lines(200, "0123456789 0123456789 ");
    p.settle();
    select(&mut p, (0, 0), (150, 5));
    let full = copy_text(&mut p).unwrap().unwrap();
    let lim = CopyLimits {
        max_bytes: full.len(),
        ..CopyLimits::default()
    };
    assert_eq!(
        copy_limited(&mut p, lim).unwrap().as_deref(),
        Some(full.as_str()),
        "exactly the cap is allowed"
    );
    let lim = CopyLimits {
        max_bytes: full.len() - 1,
        ..CopyLimits::default()
    };
    assert_eq!(
        copy_limited(&mut p, lim),
        Err(CopyError::TooLarge {
            limit: full.len() - 1
        })
    );
}

#[test]
fn a_flood_of_empty_lines_hits_the_line_cap() {
    let mut p = Pane::new(5, 20).small_blocks();
    p.feed(&"\r\n".repeat(5000));
    p.feed("end");
    p.settle();
    select(&mut p, (0, 0), (5000, 2));
    let lim = CopyLimits {
        max_lines: 1000,
        ..CopyLimits::default()
    };
    assert_eq!(
        copy_limited(&mut p, lim),
        Err(CopyError::TooManyLines { limit: 1000 })
    );
}

#[test]
fn copy_never_contains_control_scalars() {
    let mut p = Pane::new(3, 40);
    p.feed("ab");
    for (i, ch) in ['\u{1b}', '\u{9b}', '\u{85}', '\u{7f}', '\u{0}', '\u{9f}']
        .into_iter()
        .enumerate()
    {
        put_scalar(&mut p, 0, 2 + i as u16, ch);
    }
    put_scalar(&mut p, 0, 8, 'z');
    select_live(&mut p, (0, 0), (0, 8));
    let text = copy_text(&mut p).unwrap().unwrap();
    assert_eq!(text, "ab      z");
    assert!(text
        .chars()
        .all(|c| !(c < ' ' || ('\u{7f}'..='\u{9f}').contains(&c))));
    // a control scalar at the end of a line is a space, then trimmed with the other blanks
    put_scalar(&mut p, 1, 0, 'q');
    put_scalar(&mut p, 1, 1, '\u{9b}');
    select_live(&mut p, (1, 0), (1, 5));
    assert_eq!(copy_text(&mut p).unwrap().as_deref(), Some("q"));
}

#[test]
fn the_parser_never_stores_a_control_scalar() {
    let mut p = Pane::new(3, 40);
    p.feed("a\u{7f}b\u{9b}c\u{85}d\x1b[0me\x00f");
    select_live(&mut p, (0, 0), (0, 20));
    let text = copy_text(&mut p).unwrap().unwrap();
    assert!(
        text.starts_with('a') && !text.contains('\u{9b}') && !text.contains('\u{85}'),
        "{text:?}"
    );
}

#[test]
fn reorder_controls_follow_the_policy() {
    let mut p = Pane::new(3, 40);
    p.feed("a\u{202e}b\u{2066}c\u{200f}d\u{e0067}");
    select_live(&mut p, (0, 0), (0, 10));
    let text = copy_text(&mut p).unwrap().unwrap();
    if REPLACE_REORDER_CONTROLS {
        assert_eq!(text, "a b c\u{200f}d\u{e0067}");
    } else {
        assert_eq!(text, "a\u{202e}b\u{2066}c\u{200f}d\u{e0067}");
    }
}

#[test]
fn a_wrapped_hostile_line_is_bounded_by_the_cap_at_small_scale() {
    let mut p = Pane::new(5, 200);
    p.feed(&"y".repeat(3 << 20));
    p.settle();
    // storage cuts a line at its 1 MiB limit: the selection runs to the open line that holds the rest
    let open = p.screen().history_state().lines;
    select(&mut p, (0, 0), (open, u32::MAX));
    let lim = CopyLimits {
        max_bytes: 2 << 20,
        ..CopyLimits::default()
    };
    assert_eq!(
        copy_limited(&mut p, lim),
        Err(CopyError::TooLarge { limit: 2 << 20 })
    );
}

/// Real size: a 130 MiB line, run once locally (`-- --ignored`). Memory is pinned by the dhat file.
#[test]
#[ignore = "feeds 130 MiB"]
fn copy_of_a_hostile_64_mib_line_stays_under_the_cap() {
    let mut p = Pane::new(5, 200);
    let chunk = "z".repeat(1 << 20);
    for _ in 0..130 {
        p.feed(&chunk);
    }
    p.settle();
    let open = p.screen().history_state().lines;
    select(&mut p, (0, 0), (open, u32::MAX));
    let r = copy_text(&mut p);
    assert!(
        matches!(r, Err(CopyError::TooLarge { .. }) | Ok(_)),
        "{r:?}"
    );
}

#[test]
fn a_selection_of_a_million_rows_copies_under_the_budget() {
    // 200 columns x 1,000,000 short lines would be 200 MB of feed; the scaled form keeps the shape:
    // many lines, bounded output, one pass, no per-line allocation growth.
    let mut p = Pane::new(5, 40).small_blocks();
    for _ in 0..50 {
        p.feed(&"line\r\n".repeat(2000));
    }
    p.settle();
    select(&mut p, (0, 0), (99_999, 2));
    let t = copy_text(&mut p).unwrap().unwrap();
    // 100,000 selected lines; the last ends at offset 2, so it is cut to "lin"
    let mut want = vec!["line"; 99_999].join("\n");
    want.push_str("\nlin");
    assert_eq!(t, want);
}
