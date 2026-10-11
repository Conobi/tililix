//! A shader file's one-line description, taken from its leading comment: shown under its name
//! in the profile editor. The bytes are untrusted; the result is plain, safe-to-show text.

/// Most bytes of a file read for its description.
pub const HEADER_READ_BYTES: usize = 8 * 1024;

/// Longest description, in characters, the ellipsis included.
pub const MAX_DESCRIPTION_CHARS: usize = 120;

/// The first non-empty line of the file's leading comment (a block of `//` lines, or one
/// `/* */`), which may sit before or right after a leading `#pragma tililix` line, its markers
/// trimmed, made safe to show (no control or format characters, invalid UTF-8 replaced) and
/// cut to [`MAX_DESCRIPTION_CHARS`] with an ellipsis. `None` when the file does not start with
/// a comment, or its first comment says nothing. Reads at most [`HEADER_READ_BYTES`] of
/// `bytes`; never panics.
pub fn header_description(bytes: &[u8]) -> Option<String> {
    let head = &bytes[..bytes.len().min(HEADER_READ_BYTES)];
    let text = String::from_utf8_lossy(head);
    let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
    let rest = after_marker(text.trim_start());
    if rest.starts_with("//") {
        rest.lines()
            .map_while(|line| line.trim_start().strip_prefix("//"))
            .find_map(|line| shown(line.trim_start_matches('/')))
    } else if let Some(body) = rest.strip_prefix("/*") {
        let body = body.split("*/").next().unwrap_or_default();
        body.lines()
            .find_map(|line| shown(line.trim().trim_start_matches('*')))
    } else {
        None
    }
}

/// `text` without one leading `#pragma tililix` line and the blank lines after it.
fn after_marker(text: &str) -> &str {
    let (first, rest) = text.split_once('\n').unwrap_or((text, ""));
    let marker = first
        .trim()
        .strip_prefix('#')
        .is_some_and(|directive| directive.split_whitespace().eq(["pragma", "tililix"]));
    if marker {
        rest.trim_start()
    } else {
        text
    }
}

/// One comment line as shown: whitespace made plain spaces, control and format characters
/// dropped, trimmed, capped; `None` when nothing is left.
fn shown(line: &str) -> Option<String> {
    let spaced: String = line
        .chars()
        .map(|c| if c.is_whitespace() { ' ' } else { c })
        .collect();
    let safe = crate::text::display_safe(&spaced);
    let safe = safe.trim();
    if safe.is_empty() {
        return None;
    }
    if safe.chars().count() <= MAX_DESCRIPTION_CHARS {
        return Some(safe.to_owned());
    }
    let kept: String = safe.chars().take(MAX_DESCRIPTION_CHARS - 1).collect();
    Some(format!("{}…", kept.trim_end()))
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
    fn the_first_line_of_a_leading_line_comment_block() {
        assert_eq!(
            describe("// CRT effect with scanlines\n// by someone\nvoid main() {}"),
            Some("CRT effect with scanlines".into())
        );
        assert_eq!(
            describe("\n\n   //\n///   Glow around text  \n// more\n"),
            Some("Glow around text".into()),
            "blank lines and an empty comment line are skipped; extra slashes trimmed"
        );
        assert_eq!(
            describe("\u{feff}// with a BOM\n"),
            Some("with a BOM".into())
        );
    }

    #[test]
    fn the_first_line_of_a_leading_block_comment() {
        assert_eq!(
            describe("/*\n * Sonic boom cursor\n * second line\n */\nvoid f(){}"),
            Some("Sonic boom cursor".into())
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
