//! A shader file's description, taken from its leading comment: shown under its name in the
//! profile editor (capped) and in the first-run setup (whole). The bytes are untrusted; the
//! result is plain, safe-to-show text.

/// Most bytes of a file read for its description.
pub const HEADER_READ_BYTES: usize = 8 * 1024;

/// Longest description, in characters, the ellipsis included.
pub const MAX_DESCRIPTION_CHARS: usize = 120;

/// [`header_sentence`] cut by [`cap_description`], for a view with little room.
pub fn header_description(bytes: &[u8]) -> Option<String> {
    header_sentence(bytes).map(|sentence| cap_description(&sentence))
}

/// `text` cut to [`MAX_DESCRIPTION_CHARS`] characters, the ellipsis included, when longer.
pub fn cap_description(text: &str) -> String {
    if text.chars().count() <= MAX_DESCRIPTION_CHARS {
        return text.to_owned();
    }
    let kept: String = text.chars().take(MAX_DESCRIPTION_CHARS - 1).collect();
    format!("{}…", kept.trim_end())
}

/// The first sentence of the file's leading comment (a block of `//` lines, or one `/* */`,
/// which may sit before or right after a leading `#pragma tililix` line): its first paragraph
/// (lines up to the first empty one, markers trimmed, joined with spaces), cut after the first
/// `.`, `!` or `?` that ends a word. Made safe to show (no control or format characters,
/// invalid UTF-8 replaced) but not capped: only [`HEADER_READ_BYTES`] bounds it. `None` when
/// the file does not start with a comment, or its first comment says nothing. Never panics.
pub fn header_sentence(bytes: &[u8]) -> Option<String> {
    let head = &bytes[..bytes.len().min(HEADER_READ_BYTES)];
    let text = String::from_utf8_lossy(head);
    let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
    let rest = after_marker(text.trim_start());
    let lines: Vec<String> = if rest.starts_with("//") {
        rest.lines()
            .map_while(|line| line.trim_start().strip_prefix("//"))
            .map(|line| cleaned(line.trim_start_matches('/')))
            .collect()
    } else {
        let body = rest.strip_prefix("/*")?;
        let body = body.split("*/").next().unwrap_or_default();
        body.lines()
            .map(|line| cleaned(line.trim().trim_start_matches('*')))
            .collect()
    };
    let paragraph: Vec<String> = lines
        .into_iter()
        .skip_while(String::is_empty)
        .take_while(|line| !line.is_empty())
        .collect();
    let joined = paragraph.join(" ");
    (!joined.is_empty()).then(|| first_sentence(&joined).to_owned())
}

/// `text` up to and with its first `.`, `!` or `?` followed by a space or the end; all of it
/// when there is none.
fn first_sentence(text: &str) -> &str {
    let mut chars = text.char_indices().peekable();
    while let Some((at, c)) = chars.next() {
        let ends = chars.peek().is_none_or(|&(_, next)| next == ' ');
        if matches!(c, '.' | '!' | '?') && ends {
            return &text[..at + c.len_utf8()];
        }
    }
    text
}

/// `text` without one leading `#pragma tililix` line and the blank lines after it. The line
/// may be spliced with `\` and carry comments after the marker.
fn after_marker(text: &str) -> &str {
    let mut directive = String::new();
    let mut rest = text;
    loop {
        let (line, after) = rest.split_once('\n').unwrap_or((rest, ""));
        rest = after;
        match line.trim_end_matches('\r').strip_suffix('\\') {
            Some(spliced) if !after.is_empty() => directive.push_str(spliced),
            _ => {
                directive.push_str(line);
                break;
            }
        }
    }
    let code = without_comments(&directive);
    let marker = code
        .trim()
        .strip_prefix('#')
        .is_some_and(|words| words.split_whitespace().eq(["pragma", "tililix"]));
    if marker {
        rest.trim_start()
    } else {
        text
    }
}

/// One line with its `/* */` comments made spaces and a `//` comment dropped.
fn without_comments(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut rest = line;
    loop {
        let block = rest.find("/*");
        let to_end = rest.find("//");
        match (block, to_end) {
            (Some(open), to_end) if to_end.is_none_or(|end| open < end) => {
                out.push_str(&rest[..open]);
                out.push(' ');
                match rest[open + 2..].find("*/") {
                    Some(close) => rest = &rest[open + 2 + close + 2..],
                    None => return out,
                }
            }
            (_, Some(end)) => {
                out.push_str(&rest[..end]);
                return out;
            }
            _ => {
                out.push_str(rest);
                return out;
            }
        }
    }
}

/// One comment line made safe to show: whitespace made plain spaces, control and format
/// characters dropped, trimmed; empty when nothing is left.
fn cleaned(line: &str) -> String {
    let spaced: String = line
        .chars()
        .map(|c| if c.is_whitespace() { ' ' } else { c })
        .collect();
    crate::text::display_safe(&spaced).trim().to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    /// The description of `text`.
    fn describe(text: &str) -> Option<String> {
        header_description(text.as_bytes())
    }

    #[test]
    fn header_sentence_is_the_first_sentence_of_the_first_paragraph_uncapped() {
        let long = "Koi pond: a few koi swim in quiet water behind the text, under shifting \
                    light, and lily";
        let text = format!("// {long}\n// pads float along its edges. More here.\n//\n// Next.\n");
        assert_eq!(
            header_sentence(text.as_bytes()).as_deref(),
            Some(format!("{long} pads float along its edges.").as_str()),
            "joined across lines, past the one-line cap, cut after the first sentence"
        );
        assert_eq!(
            header_sentence(b"/* Rain: drops fall\n * slowly. Then more. */").as_deref(),
            Some("Rain: drops fall slowly.")
        );
        assert_eq!(
            header_sentence(b"// No full stop, v1.2 here\n").as_deref(),
            Some("No full stop, v1.2 here"),
            "a dot inside a word ends nothing"
        );
        assert_eq!(
            header_sentence(b"// a\x1b[31mb.\n").as_deref(),
            Some("a[31mb.")
        );
        assert_eq!(header_sentence(b"void main() {}\n"), None);
    }

    #[test]
    fn a_sentence_wrapped_over_lines_is_joined_and_cut_at_its_end() {
        assert_eq!(
            describe("// Koi pond: a few koi swim\n// behind the text. More.\n//\n// Next.\n"),
            Some("Koi pond: a few koi swim behind the text.".into())
        );
        assert_eq!(
            describe("/* Rain: drops fall\n * slowly. Then more. */"),
            Some("Rain: drops fall slowly.".into())
        );
    }

    #[test]
    fn cap_description_cuts_only_what_is_longer_than_the_cap() {
        let fits = "a".repeat(MAX_DESCRIPTION_CHARS);
        assert_eq!(cap_description(&fits), fits);
        let cut = cap_description(&format!("{fits}b"));
        assert_eq!(cut.chars().count(), MAX_DESCRIPTION_CHARS);
        assert!(cut.ends_with('…'));
    }

    #[test]
    fn a_long_sentence_is_cut_with_an_ellipsis_across_lines() {
        let line = "word ".repeat(15);
        let text = format!("// {line}\n// {line}\n// end.\n");
        let cut = describe(&text).expect("a description");
        assert!((MAX_DESCRIPTION_CHARS - 1..=MAX_DESCRIPTION_CHARS).contains(&cut.chars().count()));
        assert!(cut.ends_with('…'));
        assert!(header_sentence(text.as_bytes()).is_some_and(|s| s.ends_with("end.")));
    }

    #[test]
    fn header_description_after_a_commented_or_spliced_marker() {
        assert_eq!(
            describe("#pragma tililix // the marker\n// Koi pond\n"),
            Some("Koi pond".into())
        );
        assert_eq!(
            describe("#pragma tililix /* marker */\n// Koi pond\n"),
            Some("Koi pond".into())
        );
        assert_eq!(
            describe("#pragma \\\ntililix\n\n// Koi pond\n"),
            Some("Koi pond".into())
        );
        assert_eq!(
            describe("# pragma \\\r\n tililix \\\n\n// Koi pond\n"),
            Some("Koi pond".into())
        );
        assert_eq!(describe("#pragma tililix buffer A // x\n// late\n"), None);
    }

    #[test]
    fn header_description_after_the_marker() {
        assert_eq!(
            describe("#pragma tililix\n// Koi pond\nvec4 background() {}"),
            Some("Koi pond".into())
        );
        assert_eq!(
            describe("#pragma tililix\r\n\r\n\n/* Koi pond */\n"),
            Some("Koi pond".into())
        );
        assert_eq!(
            describe("  # pragma  tililix  \n// spaced\n"),
            Some("spaced".into())
        );
        assert_eq!(
            describe("// before\n#pragma tililix\n// after\n"),
            Some("before".into())
        );
        assert_eq!(
            describe("#pragma tililix\n#pragma tililix buffer A\n// late\n"),
            None
        );
        assert_eq!(describe("#pragma tililix buffer A\n// late\n"), None);
        assert_eq!(describe("#pragma tililixx\n// late\n"), None);
        assert_eq!(describe("#pragma tililix"), None);
    }

    #[test]
    fn the_first_paragraph_of_a_leading_line_comment_block() {
        assert_eq!(
            describe("// CRT effect with scanlines\n// by someone\nvoid main() {}"),
            Some("CRT effect with scanlines by someone".into()),
            "no sentence end: the whole first paragraph"
        );
        assert_eq!(
            describe("\n\n   //\n///   Glow around text.  \n// more\n"),
            Some("Glow around text.".into()),
            "blank lines and an empty comment line are skipped; extra slashes trimmed"
        );
        assert_eq!(
            describe("\u{feff}// with a BOM\n"),
            Some("with a BOM".into())
        );
    }

    #[test]
    fn the_first_sentence_of_a_leading_block_comment() {
        assert_eq!(
            describe("/*\n * Sonic boom cursor.\n * second line\n */\nvoid f(){}"),
            Some("Sonic boom cursor.".into())
        );
        assert_eq!(describe("/* one line */ float x;"), Some("one line".into()));
        assert_eq!(
            describe("/**/\n// then a line comment\n"),
            None,
            "an empty block comment says nothing; only the first comment counts"
        );
    }

    #[test]
    fn no_leading_comment_no_description() {
        assert_eq!(describe("void mainImage() {} // trailing comment"), None);
        assert_eq!(describe(""), None);
        assert_eq!(describe("   \n\t\n"), None);
        assert_eq!(describe("//\n//   \n"), None, "only empty comment lines");
        assert_eq!(describe("#define X 1\n// late\n"), None);
    }

    #[test]
    fn long_descriptions_are_cut_with_an_ellipsis() {
        let long = format!("// {}\n", "é".repeat(300));
        let cut = describe(&long).expect("a description");
        assert_eq!(cut.chars().count(), MAX_DESCRIPTION_CHARS);
        assert!(cut.ends_with('…'));
        let exact = format!("// {}\n", "a".repeat(MAX_DESCRIPTION_CHARS));
        assert_eq!(
            describe(&exact).map(|d| d.chars().count()),
            Some(MAX_DESCRIPTION_CHARS),
            "exactly at the cap: kept whole"
        );
        assert!(!describe(&exact).unwrap_or_default().ends_with('…'));
    }

    /// Adversary: control characters, escapes and bidi overrides never reach the editor.
    #[test]
    fn hostile_text_is_made_safe() {
        assert_eq!(
            describe("// ev\u{202E}il\u{7}\u{1b}[2J name\n"),
            Some("evil[2J name".into())
        );
        assert_eq!(
            header_description(b"// caf\xc3\xa9 \xff ok\n"),
            Some("café \u{fffd} ok".into()),
            "invalid UTF-8 is replaced, not refused"
        );
        assert_eq!(
            header_description(b"// \x00\x01\x02\n"),
            None,
            "nothing left"
        );
    }

    proptest! {
        /// Any bytes: no panic, never past the cap, nothing a label would misrender.
        #[test]
        fn any_bytes_give_a_short_safe_description(
            bytes in proptest::collection::vec(any::<u8>(), 0..2048),
            prefix in prop_oneof![Just(&b"// "[..]), Just(&b"/* "[..]), Just(&b""[..])],
        ) {
            let mut text = prefix.to_vec();
            text.extend_from_slice(&bytes);
            if let Some(d) = header_description(&text) {
                prop_assert!(!d.is_empty());
                prop_assert!(d.chars().count() <= MAX_DESCRIPTION_CHARS);
                prop_assert_eq!(crate::text::display_safe(&d), d.clone());
                prop_assert_eq!(d.trim(), d.as_str());
            }
        }
    }
}
