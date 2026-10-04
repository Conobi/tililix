//! Plain-text sanitising of untrusted notification text, and the strings
//! built from it.
//!
//! The step order in [`sanitize`] is normative: it decides which lines
//! survive the line limit and which line becomes the title.

use unicode_segmentation::UnicodeSegmentation;

/// Body lines kept from the raw text, counted before empty lines are dropped.
pub const MAX_BODY_LINES: usize = 20;
/// A sanitised title, ellipsis included.
pub const MAX_TITLE_GRAPHEMES: usize = 128;
/// A sanitised body, all lines and their LFs together, ellipsis included.
pub const MAX_BODY_GRAPHEMES: usize = 1024;
/// Length of the tab-title part of an attribution label.
pub const MAX_LABEL_GRAPHEMES: usize = 64;
/// Length of a desktop notification summary, `"<label> — <title>"`.
pub const MAX_SUMMARY_GRAPHEMES: usize = 128;
/// Length of a toast title, `"<label>: <title>"` plus maybe a body line.
pub const MAX_TOAST_TITLE_GRAPHEMES: usize = 96;

/// Code points kept per grapheme cluster; the rest of the cluster is
/// dropped. One cluster can otherwise be unbounded (a base plus a million
/// combining marks). The longest RGI emoji ZWJ sequence (kiss with two skin
/// tones) is 10 code points and real combining stacks stay well below 16,
/// so legitimate text is untouched while Zalgo stacks are flattened.
pub const MAX_CLUSTER_CHARS: usize = 16;
/// Byte ceiling of a title, applied after [`MAX_TITLE_GRAPHEMES`]: a
/// cluster can be many bytes, and these strings end up on D-Bus and in
/// widgets. Every `*_BYTES` limit plays the same role for its string.
pub const MAX_TITLE_BYTES: usize = 512;
/// Byte ceiling of a body, applied after [`MAX_BODY_GRAPHEMES`].
pub const MAX_BODY_BYTES: usize = 4096;
/// The whole attribution label, pane number included.
pub const MAX_LABEL_BYTES: usize = 256;
/// Byte ceiling of a desktop notification summary, the D-Bus `summary`.
pub const MAX_SUMMARY_BYTES: usize = 512;
/// Byte ceiling of a toast title, body line included.
pub const MAX_TOAST_TITLE_BYTES: usize = 384;

/// Marks a cut string; counts towards the limit it was cut to.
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
/// 3. Per line, collapse whitespace runs to one space, trim the edge grapheme
///    clusters made only of whitespace and `Default_Ignorable_Code_Point`s,
///    and drop empty lines.
/// 4. An empty title takes the first body line.
/// 5. Truncate by grapheme clusters (title 128, body 1024) with `…`.
///
/// Every cluster is also capped at [`MAX_CLUSTER_CHARS`] code points, and
/// title and body at [`MAX_TITLE_BYTES`] and [`MAX_BODY_BYTES`].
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
    let title = bound(&title, MAX_TITLE_GRAPHEMES, MAX_TITLE_BYTES);
    let body = bound(&lines.join("\n"), MAX_BODY_GRAPHEMES, MAX_BODY_BYTES);
    if title.is_empty() && body.is_empty() {
        return None;
    }
    Some(Sanitized { title, body })
}

/// Shortens `s` to at most `max` grapheme clusters, the last being `…` when
/// anything was cut, and caps each cluster at [`MAX_CLUSTER_CHARS`] code
/// points. Never splits a cluster otherwise.
pub fn truncate_graphemes(s: &str, max: usize) -> String {
    bound(s, max, usize::MAX)
}

/// [`truncate_graphemes`] with a byte ceiling too: the result, `…`
/// included, is at most `max` clusters and `max_bytes` bytes.
fn bound(s: &str, max: usize, max_bytes: usize) -> String {
    let mut out = String::new();
    // `out.len()` after each kept cluster.
    let mut ends = Vec::new();
    let mut cut = false;
    for cluster in s.graphemes(true).map(cap_cluster) {
        if ends.len() == max || out.len() + cluster.len() > max_bytes {
            cut = true;
            break;
        }
        out.push_str(cluster);
        ends.push(out.len());
    }
    if !cut {
        return out;
    }
    if max == 0 || max_bytes < ELLIPSIS.len() {
        return String::new();
    }
    // Drop clusters until the ellipsis fits in both limits.
    while let Some(&end) = ends.last() {
        if ends.len() < max && end + ELLIPSIS.len() <= max_bytes {
            break;
        }
        ends.pop();
    }
    out.truncate(ends.last().copied().unwrap_or(0));
    out.truncate(out.trim_end().len());
    out.push_str(ELLIPSIS);
    out
}

/// The first [`MAX_CLUSTER_CHARS`] code points of `cluster`. A cut that
/// ends on a ZWJ drops it too: a trailing ZWJ would join the next emoji
/// into one cluster again (UAX #29 GB11), undoing the cap.
fn cap_cluster(cluster: &str) -> &str {
    match cluster.char_indices().nth(MAX_CLUSTER_CHARS) {
        Some((end, _)) => cluster[..end].trim_end_matches('\u{200d}'),
        None => cluster,
    }
}

/// The sanitised tab title, plus `" › #N"` when `pane_number` is given. The
/// caller passes a number only when the tab has more than one pane.
///
/// A program can set its own tab title (OSC 0/2), so the label names the
/// source tab and pane but cannot prove which program wrote the text.
pub fn attribution_label(tab_title: &str, pane_number: Option<u32>) -> String {
    let title = bound(
        &clean_line(tab_title),
        MAX_LABEL_GRAPHEMES,
        MAX_LABEL_BYTES - LONGEST_PANE_SUFFIX.len(),
    );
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
/// Both parts are cleaned again, so an unsanitised label cannot get through.
pub fn desktop_summary(label: &str, title: &str) -> String {
    let joined = format!("{} — {}", clean_label(label), clean_title(title));
    bound(&joined, MAX_SUMMARY_GRAPHEMES, MAX_SUMMARY_BYTES)
}

/// The toast title: `"<label>: <title>"`, followed by `" — <first body line>"`
/// when the whole still fits in [`MAX_TOAST_TITLE_GRAPHEMES`] and
/// [`MAX_TOAST_TITLE_BYTES`]. Every part is cleaned again.
pub fn toast_title(label: &str, title: &str, body: &str) -> String {
    let whole = truncate_graphemes(
        &format!("{}: {}", clean_label(label), clean_title(title)),
        usize::MAX,
    );
    let head = bound(&whole, MAX_TOAST_TITLE_GRAPHEMES, MAX_TOAST_TITLE_BYTES);
    if head != whole {
        return head;
    }
    let Some(line) = body
        .lines()
        .next()
        .map(clean_line)
        .filter(|l| !l.is_empty())
    else {
        return head;
    };
    let full = truncate_graphemes(&format!("{head} — {line}"), usize::MAX);
    let fits = full.len() <= MAX_TOAST_TITLE_BYTES
        && full.graphemes(true).count() <= MAX_TOAST_TITLE_GRAPHEMES;
    if fits {
        full
    } else {
        head
    }
}

/// The longest suffix [`attribution_label`] appends.
const LONGEST_PANE_SUFFIX: &str = " › #4294967295";

/// A label as [`attribution_label`] would bound it, whatever the caller
/// passed. Idempotent on [`attribution_label`] output.
pub(crate) fn clean_label(label: &str) -> String {
    let max = MAX_LABEL_GRAPHEMES + LONGEST_PANE_SUFFIX.graphemes(true).count();
    bound(&clean_line(label), max, MAX_LABEL_BYTES)
}

/// A title as [`sanitize`] would bound it.
fn clean_title(title: &str) -> String {
    bound(&clean_line(title), MAX_TITLE_GRAPHEMES, MAX_TITLE_BYTES)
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
    trim_invisible_clusters(&out).to_owned()
}

/// `s` without the leading and trailing grapheme clusters made only of
/// whitespace and `Default_Ignorable_Code_Point`s. Whole clusters only: a
/// trailing VS16 or emoji tag sequence belongs to a visible base and stays.
fn trim_invisible_clusters(s: &str) -> &str {
    let invisible = |g: &str| {
        g.chars()
            .all(|c| c.is_whitespace() || is_default_ignorable(c))
    };
    let Some(start) = s
        .grapheme_indices(true)
        .find(|&(_, g)| !invisible(g))
        .map(|(i, _)| i)
    else {
        return "";
    };
    let end = s
        .grapheme_indices(true)
        .rev()
        .find(|&(_, g)| !invisible(g))
        .map_or(s.len(), |(i, g)| i + g.len());
    &s[start..end]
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
        // Grapheme_Cluster_Break=Extend: after a visible base they belong to
        // its cluster, so only a cluster of their own is trimmed.
        let extending = ['\u{34f}', '\u{200d}', '\u{fe0f}', '\u{e0100}'];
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
            let raw = if extending.contains(&c) {
                format!("{c}x {c}")
            } else {
                format!("{c}x{c}")
            };
            assert_eq!(title_of(&raw), "x", "U+{code:04X} at the edges");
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
    fn edge_trimming_keeps_emoji_clusters_whole() {
        let heart = "\u{2764}\u{fe0f}";
        assert_eq!(title_of(&format!("love {heart}")), format!("love {heart}"));
        assert_eq!(title_of(&format!("{heart} love")), format!("{heart} love"));
        assert_eq!(title_of(heart), heart);
        let england = "\u{1f3f4}\u{e0067}\u{e0062}\u{e0065}\u{e006e}\u{e0067}\u{e007f}";
        assert_eq!(title_of(&format!("go {england}")), format!("go {england}"));
        assert_eq!(title_of(&format!("{england} go")), format!("{england} go"));
        let keycap = "1\u{fe0f}\u{20e3}";
        assert_eq!(
            title_of(&format!("step {keycap}")),
            format!("step {keycap}")
        );
        assert_eq!(
            title_of(&format!("{keycap} step")),
            format!("{keycap} step")
        );
        let body = sanitize("t", &format!("{heart}\nok {england}")).expect("kept");
        assert_eq!(body.body, format!("{heart}\nok {england}"));
    }

    #[test]
    fn invisible_clusters_at_edges_are_still_trimmed() {
        for c in ['\u{200b}', '\u{2060}', '\u{fe0f}'] {
            let code = c as u32;
            assert_eq!(title_of(&format!("{c}x")), "x", "leading U+{code:04X}");
            assert_eq!(title_of(&format!("x {c}")), "x", "trailing U+{code:04X}");
            assert_eq!(title_of(&format!("{c}{c}")), "", "only U+{code:04X}");
        }
        let zwj = "\u{200d}\u{200d}";
        assert_eq!(graphemes(zwj), 1, "one cluster of ZWJs");
        assert_eq!(title_of(&format!("{zwj}x")), "x");
        assert_eq!(title_of(&format!("x {zwj}")), "x");
        assert_eq!(title_of(&format!("\u{200b} {zwj} \u{2060}x")), "x");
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
        assert_eq!(family.len(), 18);
        let fits = (MAX_TITLE_BYTES - '…'.len_utf8()) / family.len();
        assert_eq!(fits, 28);
        assert_eq!(t, format!("{}…", family.repeat(fits)));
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

    /// The longest RGI emoji ZWJ sequence: kiss, woman and man, two skin tones.
    const KISS: &str =
        "\u{1f469}\u{1f3fb}\u{200d}\u{2764}\u{fe0f}\u{200d}\u{1f48b}\u{200d}\u{1f468}\u{1f3fc}";

    fn zalgo(n: usize) -> String {
        format!("Z{}", "\u{336}".repeat(100)).repeat(n)
    }

    fn assert_clusters_capped(s: &str) {
        for g in s.graphemes(true) {
            assert!(
                g.chars().count() <= MAX_CLUSTER_CHARS,
                "{} chars",
                g.chars().count()
            );
        }
    }

    #[test]
    fn zalgo_clusters_are_capped_everywhere() {
        let s = sanitize(&zalgo(20), &zalgo(200)).expect("kept");
        let label = attribution_label(&zalgo(20), Some(2));
        for out in [
            &s.title,
            &s.body,
            &label,
            &desktop_summary(&zalgo(20), &zalgo(20)),
            &toast_title(&zalgo(20), &zalgo(20), &zalgo(20)),
        ] {
            assert_clusters_capped(out);
            assert!(out.starts_with('Z'));
        }
    }

    #[test]
    fn a_million_marks_on_one_base_stay_small() {
        let one = format!("a{}", "\u{301}".repeat(1 << 20));
        let s = sanitize(&one, &one).expect("kept");
        for out in [
            s.title,
            s.body,
            attribution_label(&one, None),
            desktop_summary(&one, &one),
            toast_title(&one, &one, &one),
        ] {
            assert_clusters_capped(&out);
            assert!(
                out.len() <= 4 * MAX_CLUSTER_CHARS * 3,
                "{} bytes",
                out.len()
            );
            assert!(out.starts_with('a'));
        }
    }

    #[test]
    fn the_longest_zwj_sequence_survives_intact() {
        assert_eq!(graphemes(KISS), 1, "one cluster");
        assert!(KISS.chars().count() <= MAX_CLUSTER_CHARS);
        assert_eq!(title_of(KISS), KISS);
        let body = sanitize("t", &KISS.repeat(3)).expect("kept").body;
        assert_eq!(body, KISS.repeat(3));
        assert_eq!(attribution_label(KISS, Some(1)), format!("{KISS} › #1"));
    }

    #[test]
    fn every_output_respects_its_byte_ceiling() {
        let inputs = [
            "\u{1f600}".repeat(5_000),
            KISS.repeat(500),
            zalgo(500),
            format!("a{}", "\u{301}".repeat(1 << 12)).repeat(50),
        ];
        for raw in &inputs {
            let s = sanitize(raw, raw).expect("kept");
            assert!(s.title.len() <= MAX_TITLE_BYTES, "title {}", s.title.len());
            assert!(s.body.len() <= MAX_BODY_BYTES, "body {}", s.body.len());
            let label = attribution_label(raw, Some(u32::MAX));
            assert!(label.len() <= MAX_LABEL_BYTES, "label {}", label.len());
            assert!(label.ends_with(" › #4294967295"), "the pane number is kept");
            let summary = desktop_summary(&label, &s.title);
            assert!(
                summary.len() <= MAX_SUMMARY_BYTES,
                "summary {}",
                summary.len()
            );
            let toast = toast_title(&label, &s.title, &s.body);
            assert!(
                toast.len() <= MAX_TOAST_TITLE_BYTES,
                "toast {}",
                toast.len()
            );
            for out in [&s.title, &s.body, &label, &summary, &toast] {
                assert_clusters_capped(out);
            }
        }
    }

    #[test]
    fn byte_truncation_ends_on_a_cluster_with_an_ellipsis() {
        let t = title_of(&"\u{1f600}".repeat(200));
        assert_eq!(t, format!("{}…", "\u{1f600}".repeat(127)));
        assert_eq!(t.len(), 511);
    }

    #[test]
    fn a_capped_cluster_cannot_rejoin_the_next_one() {
        // One ZWJ sequence of 17 code points: capping at 16 would end it on a
        // ZWJ, which would glue it to the next emoji when re-segmented.
        let man = "\u{1f468}";
        let long = format!("{}{man}", format!("{man}\u{200d}").repeat(8));
        assert_eq!(graphemes(&long), 1);
        let input = format!("{long}{man}x");
        assert_eq!(graphemes(&input), 3);
        for out in [title_of(&input), truncate_graphemes(&input, usize::MAX)] {
            assert_clusters_capped(&out);
            assert!(!out.contains("\u{200d}\u{1f468}x"), "{out:?}");
        }
    }

    #[test]
    fn summary_and_toast_title_clean_an_unsanitised_label() {
        let label = format!("evil\u{202e}\nlabel{}", "x".repeat(1 << 20));
        let summary = desktop_summary(&label, "done\u{7}");
        assert!(summary.starts_with("evil label"), "{summary:.40}");
        assert!(!summary.contains(['\u{202e}', '\n', '\u{7}']));
        assert!(summary.len() <= MAX_SUMMARY_BYTES);
        let toast = toast_title(&label, "done", "line\u{202e}");
        assert!(!toast.contains(['\u{202e}', '\n']));
        assert!(toast.len() <= MAX_TOAST_TITLE_BYTES);
    }
}
