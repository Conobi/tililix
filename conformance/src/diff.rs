//! Field-by-field comparison of two dumps. Paths are dot paths without indices (the position is
//! in `at`); an entry's field covers a path when equal or a prefix at a dot boundary.

use std::fmt::Debug;

use crate::dump::{Colour, ProbeDump, RowDump, ScreenProbe, StateDump, Width};

/// One differing field.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FieldDiff {
    pub path: String,
    /// Where: `row 3 col 7`, `line 2`, `reply 0`, or empty.
    pub at: String,
    pub theirs: String,
    pub ours: String,
}

/// Whether the entry field `field` covers the diff path `path`.
pub fn covers(field: &str, path: &str) -> bool {
    path == field
        || path
            .strip_prefix(field)
            .is_some_and(|rest| rest.starts_with('.'))
}

struct Acc(Vec<FieldDiff>);

impl Acc {
    fn cmp<T: PartialEq + Debug>(&mut self, path: &str, at: impl FnOnce() -> String, a: &T, b: &T) {
        if a != b {
            self.0.push(FieldDiff {
                path: path.to_owned(),
                at: at(),
                theirs: format!("{a:?}"),
                ours: format!("{b:?}"),
            });
        }
    }
}

/// Every field in which `theirs` (the oracle) and `ours` differ, in a stable order.
pub fn diff(theirs: &StateDump, ours: &StateDump) -> Vec<FieldDiff> {
    let mut acc = Acc(Vec::new());
    let none = String::new;
    acc.cmp("size", none, &theirs.size, &ours.size);
    acc.cmp("screen", none, &theirs.screen_key, &ours.screen_key);
    rows(&mut acc, "cells", &theirs.screen, &ours.screen);
    // libghostty prunes scrollback by page and by bytes, so a side holding the whole configured
    // history is compared with the other by their common last lines.
    let (mut a, mut b) = (&theirs.history[..], &ours.history[..]);
    let cap = theirs.history_cap.max(ours.history_cap);
    if cap > 0 && a.len().max(b.len()) >= cap {
        // The first line left may be the tail of one a page cut in two.
        let n = a.len().min(b.len()).saturating_sub(1);
        a = &a[a.len() - n..];
        b = &b[b.len() - n..];
    }
    acc.cmp("history.len", none, &a.len(), &b.len());
    for (i, (x, y)) in a.iter().zip(b).enumerate() {
        // libghostty's text reader leaves out cells that were never written inside a soft-wrapped
        // line (a skipped column, an inserted blank); the engine keeps them as spaces. Lines that
        // differ only by spaces are the same text.
        if x != y
            && x.chars()
                .filter(|c| *c != ' ')
                .eq(y.chars().filter(|c| *c != ' '))
        {
            continue;
        }
        acc.cmp("history", || format!("line {i}"), x, y);
    }
    acc.cmp("cursor.row", none, &theirs.cursor.row, &ours.cursor.row);
    acc.cmp("cursor.col", none, &theirs.cursor.col, &ours.cursor.col);
    acc.cmp(
        "cursor.pending_wrap",
        none,
        &theirs.cursor.pending_wrap,
        &ours.cursor.pending_wrap,
    );
    acc.cmp(
        "cursor.shape",
        none,
        &theirs.cursor.shape,
        &ours.cursor.shape,
    );
    acc.cmp(
        "cursor.visible",
        none,
        &theirs.cursor.visible,
        &ours.cursor.visible,
    );
    acc.cmp(
        "cursor.blinking",
        none,
        &theirs.cursor.blinking,
        &ours.cursor.blinking,
    );
    acc.cmp("title", none, &theirs.title, &ours.title);
    acc.cmp("pwd", none, &theirs.pwd, &ours.pwd);
    acc.cmp("colours.fg", none, &theirs.colours.fg, &ours.colours.fg);
    acc.cmp("colours.bg", none, &theirs.colours.bg, &ours.colours.bg);
    acc.cmp(
        "colours.cursor",
        none,
        &theirs.colours.cursor,
        &ours.colours.cursor,
    );
    acc.cmp(
        "colours.palette",
        none,
        &theirs.colours.palette,
        &ours.colours.palette,
    );
    acc.cmp(
        "modes.reverse_video",
        none,
        &theirs.modes.reverse_video,
        &ours.modes.reverse_video,
    );
    acc.cmp(
        "modes.mouse_tracking",
        none,
        &theirs.modes.mouse_tracking,
        &ours.modes.mouse_tracking,
    );
    acc.cmp(
        "modes.alt_screen",
        none,
        &theirs.modes.alt_screen,
        &ours.modes.alt_screen,
    );
    acc.cmp("replies", none, &theirs.replies.len(), &ours.replies.len());
    for (i, (a, b)) in theirs.replies.iter().zip(&ours.replies).enumerate() {
        if a != b {
            // Readable text, so an entry can state the reply it explains.
            let (a, b) = (String::from_utf8_lossy(a), String::from_utf8_lossy(b));
            acc.cmp("replies", || format!("reply {i}"), &a, &b);
        }
    }
    acc.cmp("events", none, &theirs.events, &ours.events);
    match (&theirs.graphics, &ours.graphics) {
        (Some(a), Some(b)) => {
            acc.cmp("graphics.order", none, &a.order(), &b.order());
            acc.cmp("graphics.placements", none, &a.canonical(), &b.canonical());
            acc.cmp("graphics.images", none, &a.images, &b.images);
        }
        (None, None) => {}
        (a, b) => acc.cmp("graphics", none, &a.is_some(), &b.is_some()),
    }
    match (&theirs.probes, &ours.probes) {
        (Some(a), Some(b)) => probes(&mut acc, a, b),
        (None, None) => {}
        (a, b) => acc.cmp("probes", none, &a.is_some(), &b.is_some()),
    }
    acc.0
}

fn rows(acc: &mut Acc, base: &str, a: &[RowDump], b: &[RowDump]) {
    let (p_rows, p_text, p_wrap, p_len) = (
        format!("{base}.rows"),
        format!("{base}.text"),
        format!("{base}.wrap"),
        format!("{base}.len"),
    );
    let (p_width, p_fg, p_bg) = (
        format!("{base}.width"),
        format!("{base}.fg"),
        format!("{base}.bg"),
    );
    let (p_ulc, p_ul, p_attrs, p_link) = (
        format!("{base}.underline_colour"),
        format!("{base}.underline"),
        format!("{base}.attrs"),
        format!("{base}.link"),
    );
    acc.cmp(&p_rows, String::new, &a.len(), &b.len());
    for (i, (x, y)) in a.iter().zip(b).enumerate() {
        let row = || format!("row {i}");
        acc.cmp(&p_text, row, &x.text, &y.text);
        acc.cmp(&p_wrap, row, &x.wrapped, &y.wrapped);
        acc.cmp(&p_len, row, &x.cells.len(), &y.cells.len());
        for (j, (c, d)) in x.cells.iter().zip(&y.cells).enumerate() {
            let at = || format!("row {i} col {j}");
            acc.cmp(&p_text, at, &c.text, &d.text);
            acc.cmp(&p_width, at, &c.width, &d.width);
            // A spacer head is never drawn, so the style it carries is not compared.
            if c.width == Width::SpacerHead && d.width == Width::SpacerHead {
                continue;
            }
            acc.cmp(&p_fg, at, &c.fg, &d.fg);
            // The oracle's reader reads a cell cleared by erase or scroll as having no background:
            // libghostty keeps that colour outside the style the reader looks at. A blank cell whose
            // oracle background is the default is therefore not compared; a printed space carries
            // its style and is.
            let cleared_blank = c.text == " " && c.bg == Colour::Default;
            if !cleared_blank {
                acc.cmp(&p_bg, at, &c.bg, &d.bg);
            }
            acc.cmp(&p_ulc, at, &c.underline_colour, &d.underline_colour);
            acc.cmp(&p_ul, at, &c.underline, &d.underline);
            acc.cmp(&p_attrs, at, &c.attrs, &d.attrs);
            acc.cmp(&p_link, at, &c.link, &d.link);
        }
    }
}

fn screen_probe(acc: &mut Acc, base: &str, a: &ScreenProbe, b: &ScreenProbe) {
    let none = String::new;
    acc.cmp(&format!("{base}.pen"), none, &a.pen, &b.pen);
    acc.cmp(
        &format!("{base}.saved_cursor"),
        none,
        &a.saved_cursor,
        &b.saved_cursor,
    );
    acc.cmp(&format!("{base}.charsets"), none, &a.charsets, &b.charsets);
    acc.cmp(
        &format!("{base}.kitty_flags"),
        none,
        &a.kitty_flags,
        &b.kitty_flags,
    );
    rows(acc, &format!("{base}.cells"), &a.cells, &b.cells);
}

fn probes(acc: &mut Acc, a: &ProbeDump, b: &ProbeDump) {
    let none = String::new;
    acc.cmp("probes.modes.len", none, &a.modes.len(), &b.modes.len());
    for (x, y) in a.modes.iter().zip(&b.modes) {
        let path = if x.ansi {
            format!("probes.modes.ansi.{}", x.number)
        } else {
            format!("probes.modes.{}", x.number)
        };
        acc.cmp(&path, none, &x.state, &y.state);
    }
    acc.cmp(
        "probes.margins.top_bottom",
        none,
        &a.top_bottom,
        &b.top_bottom,
    );
    acc.cmp(
        "probes.margins.left_right",
        none,
        &a.left_right,
        &b.left_right,
    );
    acc.cmp(
        "probes.cursor_style",
        none,
        &a.cursor_style,
        &b.cursor_style,
    );
    acc.cmp("probes.tabs", none, &a.tabs, &b.tabs);
    screen_probe(acc, "probes.active", &a.active, &b.active);
    screen_probe(acc, "probes.inactive", &a.inactive, &b.inactive);
}
