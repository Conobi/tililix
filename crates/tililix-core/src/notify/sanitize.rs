//! Plain-text sanitising of untrusted notification text, and the strings
//! built from it.
//!
//! The step order in [`sanitize`] is normative: it decides which lines
//! survive the line limit and which line becomes the title.

use unicode_segmentation::UnicodeSegmentation;

/// Body lines kept from the raw text, counted before empty lines are dropped.
pub const MAX_BODY_LINES: usize = 20;
pub const MAX_TITLE_GRAPHEMES: usize = 128;
pub const MAX_BODY_GRAPHEMES: usize = 1024;
/// Length of the tab-title part of an attribution label.
pub const MAX_LABEL_GRAPHEMES: usize = 64;
/// Length of a desktop notification summary, `"<label> — <title>"`.
pub const MAX_SUMMARY_GRAPHEMES: usize = 128;
/// Length of a toast title, `"<label>: <title>"` plus maybe a body line.
pub const MAX_TOAST_TITLE_GRAPHEMES: usize = 96;

const ELLIPSIS: &str = "…";
/// Attribution for a tab whose title sanitises to nothing.
const UNTITLED_LABEL: &str = "Terminal";

/// A notification that survived sanitising. The body's lines are joined by LF.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sanitized {
    pub title: String,
    pub body: String,
}

/// Applies the normative steps. Returns `None` when nothing is left (step 6).
///
/// 1. Split the body on LF (CR LF → LF) and keep the first 20 lines.
/// 2. Turn TAB, VT, FF, CR (and LF, which only a title can still hold) into
///    a space, then remove the other C0, DEL, C1, `Bidi_Control`,
///    U+2028/2029 and U+FEFF.
/// 3. Per line, collapse whitespace runs to one space, trim whitespace and
///    `Default_Ignorable_Code_Point`s at the edges, and drop empty lines.
/// 4. An empty title takes the first body line.
/// 5. Truncate by grapheme clusters (title 128, body 1024) with `…`.
pub fn sanitize(title: &str, body: &str) -> Option<Sanitized> {
    let body = body.replace("\r\n", "\n");
    let mut lines: Vec<String> = body
        .split('\n')
        .take(MAX_BODY_LINES)
        .map(clean_line)
        .filter(|line| !line.is_empty())
        .collect();
    let mut title = clean_line(title);
    if title.is_empty() && !lines.is_empty() {
        title = lines.remove(0);
    }
    let title = truncate_graphemes(&title, MAX_TITLE_GRAPHEMES);
    let body = truncate_graphemes(&lines.join("\n"), MAX_BODY_GRAPHEMES);
    if title.is_empty() && body.is_empty() {
        return None;
    }
    Some(Sanitized { title, body })
}

/// Shortens `s` to at most `max` grapheme clusters, the last being `…` when
/// anything was cut. Never splits a cluster.
pub fn truncate_graphemes(s: &str, max: usize) -> String {
    let starts: Vec<usize> = s
        .grapheme_indices(true)
        .map(|(i, _)| i)
        .take(max.saturating_add(1))
        .collect();
    if starts.len() <= max {
        return s.to_owned();
    }
    if max == 0 {
        return String::new();
    }
    let mut out = s[..starts[max - 1]].trim_end().to_owned();
    out.push_str(ELLIPSIS);
    out
}

/// The sanitised tab title, plus `" › #N"` when `pane_number` is given. The
/// caller passes a number only when the tab has more than one pane.
///
/// A program can set its own tab title (OSC 0/2), so the label names the
/// source tab and pane but cannot prove which program wrote the text.
pub fn attribution_label(tab_title: &str, pane_number: Option<u32>) -> String {
    let title = truncate_graphemes(&clean_line(tab_title), MAX_LABEL_GRAPHEMES);
    let title = if title.is_empty() {
        UNTITLED_LABEL.to_owned()
    } else {
        title
    };
    match pane_number {
        Some(n) => format!("{title} › #{n}"),
        None => title,
    }
}

/// The desktop notification summary: `"<label> — <title>"`, truncated.
pub fn desktop_summary(label: &str, title: &str) -> String {
    truncate_graphemes(&format!("{label} — {title}"), MAX_SUMMARY_GRAPHEMES)
}

/// The toast title: `"<label>: <title>"`, followed by `" — <first body line>"`
/// when the whole still fits in [`MAX_TOAST_TITLE_GRAPHEMES`].
pub fn toast_title(label: &str, title: &str, body: &str) -> String {
    let head = format!("{label}: {title}");
    let head_len = head.graphemes(true).count();
    if head_len >= MAX_TOAST_TITLE_GRAPHEMES {
        return truncate_graphemes(&head, MAX_TOAST_TITLE_GRAPHEMES);
    }
    match body.lines().next().filter(|line| !line.is_empty()) {
        Some(line) if head_len + 3 + line.graphemes(true).count() <= MAX_TOAST_TITLE_GRAPHEMES => {
            format!("{head} — {line}")
        }
        _ => head,
    }
}

/// Steps 2 and 3 for one line (or a title).
fn clean_line(line: &str) -> String {
    let mut out = String::with_capacity(line.len().min(4096));
    let mut gap = false;
    let spaced = line.chars().map(|c| match c {
        '\t' | '\u{b}' | '\u{c}' | '\r' | '\n' => ' ',
        c => c,
    });
    for c in spaced.filter(|&c| !is_stripped(c)) {
        if c.is_whitespace() {
            gap = true;
            continue;
        }
        if gap && !out.is_empty() {
            out.push(' ');
        }
        gap = false;
        out.push(c);
    }
    out.trim_matches(|c: char| c.is_whitespace() || is_default_ignorable(c))
        .to_owned()
}

/// Characters removed wherever they appear (step 2, after the layout
/// controls became spaces).
fn is_stripped(c: char) -> bool {
    let u = c as u32;
    u < 0x20
        || u == 0x7f
        || (0x80..=0x9f).contains(&u)
        || matches!(
            c,
            '\u{61c}'
                | '\u{200e}'
                | '\u{200f}'
                | '\u{202a}'..='\u{202e}'
                | '\u{2066}'..='\u{2069}'
                | '\u{2028}'
                | '\u{2029}'
                | '\u{feff}'
        )
}

/// `Default_Ignorable_Code_Point` (Unicode 16 DerivedCoreProperties.txt).
fn is_default_ignorable(c: char) -> bool {
    matches!(
        c,
        '\u{ad}'
            | '\u{34f}'
            | '\u{61c}'
            | '\u{115f}'..='\u{1160}'
            | '\u{17b4}'..='\u{17b5}'
            | '\u{180b}'..='\u{180f}'
            | '\u{200b}'..='\u{200f}'
            | '\u{202a}'..='\u{202e}'
            | '\u{2060}'..='\u{206f}'
            | '\u{3164}'
            | '\u{fe00}'..='\u{fe0f}'
            | '\u{feff}'
            | '\u{ffa0}'
            | '\u{fff0}'..='\u{fff8}'
            | '\u{1bca0}'..='\u{1bca3}'
            | '\u{1d173}'..='\u{1d17a}'
            | '\u{e0000}'..='\u{e0fff}'
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn graphemes(s: &str) -> usize {
        s.graphemes(true).count()
    }

    fn title_of(raw: &str) -> String {
        sanitize(raw, "").map(|s| s.title).unwrap_or_default()
    }

    #[test]
    fn strips_every_forbidden_character_class() {
        let cases: &[(&str, char)] = &[
            ("NUL", '\u{0}'),
            ("BEL", '\u{7}'),
            ("BS", '\u{8}'),
            ("ESC", '\u{1b}'),
            ("US", '\u{1f}'),
            ("DEL", '\u{7f}'),
            ("PAD", '\u{80}'),
            ("NEL", '\u{85}'),
            ("CSI", '\u{9b}'),
            ("APC", '\u{9f}'),
            ("ALM", '\u{61c}'),
            ("LRM", '\u{200e}'),
            ("RLM", '\u{200f}'),
            ("LRE", '\u{202a}'),
            ("RLE", '\u{202b}'),
            ("PDF", '\u{202c}'),
            ("LRO", '\u{202d}'),
            ("RLO", '\u{202e}'),
            ("LRI", '\u{2066}'),
            ("RLI", '\u{2067}'),
            ("FSI", '\u{2068}'),
            ("PDI", '\u{2069}'),
            ("LINE SEPARATOR", '\u{2028}'),
            ("PARAGRAPH SEPARATOR", '\u{2029}'),
            ("BOM", '\u{feff}'),
        ];
        for (name, c) in cases {
            let raw = format!("a{c}b");
            assert_eq!(title_of(&raw), "ab", "{name} must be removed from a title");
            let body = sanitize("t", &raw).expect("kept").body;
            assert_eq!(body, "ab", "{name} must be removed from a body line");
        }
    }

    #[test]
    fn layout_controls_become_spaces() {
        for (name, c) in [
            ("TAB", '\t'),
            ("VT", '\u{b}'),
            ("FF", '\u{c}'),
            ("CR", '\r'),
        ] {
            let raw = format!("a{c}b");
            assert_eq!(title_of(&raw), "a b", "{name} in a title");
            assert_eq!(
                sanitize("t", &raw).expect("kept").body,
                "a b",
                "{name} in a body line"
            );
        }
        assert_eq!(title_of("a\tb"), "a b");
        assert_eq!(title_of("a\nb"), "a b", "LF in a title is a space");
        assert_eq!(
            title_of("a \t\r\n b"),
            "a b",
            "then collapsed like any whitespace"
        );
    }

    #[test]
    fn default_ignorables_are_trimmed_at_line_edges_only() {
        for c in [
            '\u{ad}',
            '\u{34f}',
            '\u{115f}',
            '\u{180e}',
            '\u{200b}',
            '\u{200d}',
            '\u{2060}',
            '\u{3164}',
            '\u{fe0f}',
            '\u{ffa0}',
            '\u{e0001}',
            '\u{e0100}',
        ] {
            let code = c as u32;
            assert_eq!(
                title_of(&format!("{c}x{c}")),
                "x",
                "U+{code:04X} at the edges"
            );
            assert_eq!(
                title_of(&format!("x{c}y")),
                format!("x{c}y"),
                "U+{code:04X} inside a line is kept"
            );
        }
        assert_eq!(
            title_of("\u{200b} \u{200b}x"),
            "x",
            "edges are trimmed to a fixed point"
        );
    }

    #[test]
    fn whitespace_runs_collapse_and_lines_trim() {
        assert_eq!(title_of("  a \u{a0}\u{3000}\u{2003} b  "), "a b");
        let s = sanitize("t", "  one  \n\n   \n two ").expect("kept");
        assert_eq!(s.body, "one\ntwo");
    }

    #[test]
    fn crlf_splits_like_lf() {
        assert_eq!(sanitize("t", "a\r\nb").expect("kept").body, "a\nb");
    }

    #[test]
    fn markup_and_urls_pass_through_as_plain_text() {
        for raw in [
            "<b>bold</b> &amp; <i>",
            "<a href=\"https://evil\">x</a>",
            "file:///etc/passwd",
            "%s %n {0}",
        ] {
            assert_eq!(title_of(raw), raw);
        }
    }

    #[test]
    fn empty_title_takes_the_first_body_line() {
        let s = sanitize("", "first\nsecond\nthird").expect("kept");
        assert_eq!(
            (s.title.as_str(), s.body.as_str()),
            ("first", "second\nthird")
        );
        let s = sanitize(" \u{200e} ", "\n \n only ").expect("kept");
        assert_eq!((s.title.as_str(), s.body.as_str()), ("only", ""));
    }

    #[test]
    fn body_keeps_at_most_twenty_raw_lines() {
        let body: Vec<String> = (1..=25).map(|n| n.to_string()).collect();
        let s = sanitize("t", &body.join("\n")).expect("kept");
        assert_eq!(s.body.lines().count(), MAX_BODY_LINES);
        assert_eq!(s.body.lines().last(), Some("20"));
        // Empty lines count towards the limit: it applies before they are dropped.
        let padded = format!("{}x\ny", "\n".repeat(19));
        assert_eq!(sanitize("t", &padded).expect("kept").body, "x");
    }

    #[test]
    fn events_with_nothing_left_are_dropped() {
        assert_eq!(sanitize("", ""), None);
        assert_eq!(sanitize("\u{7}\u{200f}", " \r\n\t \u{feff}"), None);
    }

    #[test]
    fn truncation_counts_graphemes_and_appends_an_ellipsis() {
        let s = sanitize(&"a".repeat(200), &"b".repeat(2000)).expect("kept");
        assert_eq!(graphemes(&s.title), MAX_TITLE_GRAPHEMES);
        assert!(s.title.ends_with('…'));
        assert_eq!(graphemes(&s.body), MAX_BODY_GRAPHEMES);
        assert!(s.body.ends_with('…'));
        let exact = "c".repeat(MAX_TITLE_GRAPHEMES);
        assert_eq!(title_of(&exact), exact, "a title at the limit is untouched");
    }

    #[test]
    fn truncation_never_splits_a_cluster() {
        let family = "\u{1f468}\u{200d}\u{1f469}\u{200d}\u{1f467}";
        let t = title_of(&family.repeat(200));
        assert_eq!(graphemes(&t), MAX_TITLE_GRAPHEMES);
        assert_eq!(t, format!("{}…", family.repeat(MAX_TITLE_GRAPHEMES - 1)));
        let accented = "e\u{301}";
        let t = title_of(&accented.repeat(200));
        assert_eq!(t, format!("{}…", accented.repeat(MAX_TITLE_GRAPHEMES - 1)));
    }

    #[test]
    fn megabyte_payloads_are_bounded() {
        let huge = "x".repeat(1 << 20);
        let s = sanitize(&huge, &huge).expect("kept");
        assert_eq!(graphemes(&s.title), MAX_TITLE_GRAPHEMES);
        assert_eq!(graphemes(&s.body), MAX_BODY_GRAPHEMES);
        assert_eq!(sanitize("", &"\n".repeat(1 << 20)), None);
        let lines = "y\n".repeat(1 << 19);
        let body = sanitize("t", &lines).expect("kept").body;
        assert_eq!(body.lines().count(), MAX_BODY_LINES);
    }

    #[test]
    fn attribution_label_is_sanitised_and_numbered() {
        assert_eq!(
            attribution_label("vim \u{202e}txt.exe", Some(3)),
            "vim txt.exe › #3"
        );
        assert_eq!(attribution_label("htop", None), "htop");
        assert_eq!(
            attribution_label(" \u{200b}\u{7} ", Some(2)),
            "Terminal › #2"
        );
        let long = attribution_label(&"z".repeat(300), None);
        assert_eq!(graphemes(&long), MAX_LABEL_GRAPHEMES);
    }

    #[test]
    fn desktop_summary_joins_and_truncates() {
        assert_eq!(desktop_summary("make", "done"), "make — done");
        let long = desktop_summary(&"l".repeat(64), &"t".repeat(128));
        assert_eq!(graphemes(&long), MAX_SUMMARY_GRAPHEMES);
    }

    #[test]
    fn toast_title_appends_the_first_body_line_when_it_fits() {
        assert_eq!(
            toast_title("make", "done", "0 errors\nmore"),
            "make: done — 0 errors"
        );
        assert_eq!(toast_title("make", "done", ""), "make: done");
        let long_body = "w".repeat(MAX_TOAST_TITLE_GRAPHEMES);
        assert_eq!(toast_title("make", "done", &long_body), "make: done");
        let t = toast_title("make", &"t".repeat(200), "");
        assert_eq!(graphemes(&t), MAX_TOAST_TITLE_GRAPHEMES);
    }
}
