//! Pure log formatting and policy shared by every log source.
//!
//! GTK-free and I/O-free. The GTK crate supplies the clock, the output
//! stream and GLib's field plumbing; everything that decides what a text
//! line or a journal entry contains lives here so it can be property-tested.

use std::fmt::Write as _;

// ---------------------------------------------------------------------------
// Escaping
// ---------------------------------------------------------------------------

/// Bidi controls and Unicode line separators (Trojan Source, CVE-2021-42574).
fn is_bidi_or_separator(c: char) -> bool {
    matches!(
        c,
        '\u{061C}'
            | '\u{200E}'
            | '\u{200F}'
            | '\u{202A}'..='\u{202E}'
            | '\u{2066}'..='\u{2069}'
            | '\u{2028}'
            | '\u{2029}'
    )
}

fn escape_into(input: &str, out: &mut String, keep_lf: bool) {
    for c in input.chars() {
        match c {
            '\n' if keep_lf => out.push('\n'),
            '\t' => out.push_str("\\t"),
            '\r' => out.push_str("\\r"),
            '\n' => out.push_str("\\n"),
            '\u{0}'..='\u{1f}' | '\u{7f}' => {
                let _ = write!(out, "\\x{:02x}", u32::from(c));
            }
            '\u{80}'..='\u{9f}' => {
                let _ = write!(out, "\\u{{{:x}}}", u32::from(c));
            }
            c if is_bidi_or_separator(c) => {
                let _ = write!(out, "\\u{{{:x}}}", u32::from(c));
            }
            c => out.push(c),
        }
    }
}

/// Appends `input` with C0, DEL, C1 and bidi/separator characters escaped.
///
/// Everything else, `\` included, is copied unchanged, so escaping is
/// idempotent but deliberately not injective: `\x1b` in the input and an
/// escaped ESC look the same.
pub fn escape_message(input: &str, out: &mut String) {
    escape_into(input, out, false);
}

/// [`escape_message`], except LF is kept: a journal `MESSAGE` may span lines.
pub fn escape_message_journal(input: &str, out: &mut String) {
    escape_into(input, out, true);
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    /// 10 000 cases by default; `PROPTEST_CASES` overrides it (the mutation
    /// run lowers it).
    fn cases() -> u32 {
        std::env::var("PROPTEST_CASES")
            .ok()
            .and_then(|value| value.parse().ok())
            .unwrap_or(10_000)
    }

    /// Characters the escaper must handle, mixed into generated strings.
    const TRICKY: &[char] = &[
        '\0', '\t', '\n', '\r', '\x1b', '\x7f', '\u{85}', '\u{9f}', '\u{61c}', '\u{200e}',
        '\u{200f}', '\u{202a}', '\u{202e}', '\u{2066}', '\u{2069}', '\u{2028}', '\u{2029}', '\\',
        ' ', '\u{a0}', ':', 'é',
    ];

    fn tricky_string(max: usize) -> impl Strategy<Value = String> {
        // Ranges drawn independently of `TRICKY`'s fixed points, so the
        // proptest shrinker also explores interior code points of each
        // multi-char escaped range (not just its endpoints).
        let c0 = proptest::char::range('\u{0}', '\u{1f}');
        let del_c1 = proptest::char::range('\u{7f}', '\u{9f}');
        let bidi_embed = proptest::char::range('\u{202a}', '\u{202e}');
        let bidi_isolate = proptest::char::range('\u{2066}', '\u{2069}');
        proptest::collection::vec(
            prop_oneof![
                2 => any::<char>(),
                2 => proptest::sample::select(TRICKY),
                1 => c0,
                1 => del_c1,
                1 => bidi_embed,
                1 => bidi_isolate,
            ],
            0..max,
        )
        .prop_map(String::from_iter)
    }

    /// C0, DEL, C1 (all `char::is_control`) plus the escaped bidi set.
    fn forbidden(c: char) -> bool {
        c.is_control()
            || matches!(
                c,
                '\u{61c}'
                    | '\u{200e}'
                    | '\u{200f}'
                    | '\u{202a}'..='\u{202e}'
                    | '\u{2066}'..='\u{2069}'
                    | '\u{2028}'
                    | '\u{2029}'
            )
    }

    fn escaped(input: &str) -> String {
        let mut out = String::new();
        escape_message(input, &mut out);
        out
    }

    #[test]
    fn escape_examples() {
        assert_eq!(escaped("a\tb\rc\nd"), "a\\tb\\rc\\nd");
        assert_eq!(escaped("\x1b[31m\x7f\0"), "\\x1b[31m\\x7f\\x00");
        assert_eq!(
            escaped("\u{85}\u{202e}\u{2028}"),
            "\\u{85}\\u{202e}\\u{2028}"
        );
        assert_eq!(escaped("back\\slash é"), "back\\slash é");
        let mut journal = String::new();
        escape_message_journal("a\nb\x1bc", &mut journal);
        assert_eq!(journal, "a\nb\\x1bc");
    }

    /// Exhaustively checks every Unicode scalar against `forbidden`, which is
    /// written independently of `is_bidi_or_separator` (explicit ranges, no
    /// call into the implementation), so a drifted escape set is caught even
    /// if the implementation and this test were edited by the same mistake.
    #[test]
    fn escape_set_is_exact() {
        for code_point in 0..=0x0010_FFFFu32 {
            // `char::from_u32` returns `None` for the surrogate range
            // (D800..=DFFF), which is not a valid scalar value.
            let Some(c) = char::from_u32(code_point) else {
                continue;
            };
            let input = c.to_string();

            let out = escaped(&input);
            assert_eq!(
                out != input,
                forbidden(c),
                "escape_message U+{code_point:04X} ({c:?}): got {out:?}"
            );

            let mut journal = String::new();
            escape_message_journal(&input, &mut journal);
            let journal_should_change = c != '\n' && forbidden(c);
            assert_eq!(
                journal != input,
                journal_should_change,
                "escape_message_journal U+{code_point:04X} ({c:?}): got {journal:?}"
            );
        }
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(cases()))]

        #[test]
        fn escaped_output_has_no_control_chars(input in tricky_string(64)) {
            let out = escaped(&input);
            prop_assert!(!out.chars().any(forbidden), "{out:?}");
            let mut journal = String::new();
            escape_message_journal(&input, &mut journal);
            prop_assert!(!journal.chars().any(|c| c != '\n' && forbidden(c)), "{journal:?}");
        }

        #[test]
        fn escaping_is_idempotent(input in tricky_string(64)) {
            let once = escaped(&input);
            prop_assert_eq!(escaped(&once), once);
        }

        #[test]
        fn escaping_is_identity_on_safe_text(input in tricky_string(64)) {
            let safe: String = input.chars().filter(|&c| !forbidden(c)).collect();
            prop_assert_eq!(escaped(&safe), safe);
        }
    }
}
