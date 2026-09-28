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

/// Escapes `input` into one whitespace-free, non-empty token (`""` → `-`).
pub fn token_escape(input: &str) -> String {
    if input.is_empty() {
        return "-".to_owned();
    }
    let unspaced: String = input
        .chars()
        .map(|c| if c.is_whitespace() { '_' } else { c })
        .collect();
    let mut out = String::with_capacity(unspaced.len());
    escape_message(&unspaced, &mut out);
    out
}

/// The target as shown in text output: a trailing `::imp` is dropped.
pub fn display_target(target: &str) -> String {
    token_escape(target.strip_suffix("::imp").unwrap_or(target))
}

// ---------------------------------------------------------------------------
// Caps
// ---------------------------------------------------------------------------

/// Largest number of message bytes formatted per record.
pub const MESSAGE_BYTE_CAP: usize = 16_384;
/// Largest number of lines one text record occupies.
pub const LINE_CAP: usize = 50;

/// The longest prefix of at most [`MESSAGE_BYTE_CAP`] bytes ending on a char
/// boundary, and how many bytes were cut.
pub fn cap16k(msg: &str) -> (&str, usize) {
    if msg.len() <= MESSAGE_BYTE_CAP {
        return (msg, 0);
    }
    let mut end = MESSAGE_BYTE_CAP;
    while !msg.is_char_boundary(end) {
        end -= 1;
    }
    (&msg[..end], msg.len() - end)
}

/// `msg` without its trailing `\n`s; a trailing `\r` is kept (and escaped later).
pub fn trim_trailing_lf(msg: &str) -> &str {
    msg.trim_end_matches('\n')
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
    ///
    /// Includes non-ASCII Unicode `Zs` space separators (`\u{a0}`,
    /// `\u{1680}`, `\u{202f}`, `\u{205f}`, `\u{3000}`) since `any::<char>()`
    /// almost never samples them and `token_escape` must collapse all of
    /// `char::is_whitespace`, not just ASCII space/tab/newline.
    const TRICKY: &[char] = &[
        '\0', '\t', '\n', '\r', '\x1b', '\x7f', '\u{85}', '\u{9f}', '\u{61c}', '\u{200e}',
        '\u{200f}', '\u{202a}', '\u{202e}', '\u{2066}', '\u{2069}', '\u{2028}', '\u{2029}', '\\',
        ' ', '\u{a0}', '\u{1680}', '\u{202f}', '\u{205f}', '\u{3000}', ':', 'é',
    ];

    fn tricky_string(max: usize) -> impl Strategy<Value = String> {
        // Ranges drawn independently of `TRICKY`'s fixed points, so the
        // proptest shrinker also explores interior code points of each
        // multi-char escaped range (not just its endpoints).
        let c0 = proptest::char::range('\u{0}', '\u{1f}');
        let del_c1 = proptest::char::range('\u{7f}', '\u{9f}');
        let bidi_embed = proptest::char::range('\u{202a}', '\u{202e}');
        let bidi_isolate = proptest::char::range('\u{2066}', '\u{2069}');
        // EN QUAD .. HAIR SPACE: the contiguous Unicode whitespace block
        // `TRICKY`'s fixed points don't cover.
        let unicode_space = proptest::char::range('\u{2000}', '\u{200a}');
        proptest::collection::vec(
            prop_oneof![
                2 => any::<char>(),
                2 => proptest::sample::select(TRICKY),
                1 => c0,
                1 => del_c1,
                1 => bidi_embed,
                1 => bidi_isolate,
                1 => unicode_space,
            ],
            0..max,
        )
        .prop_map(String::from_iter)
    }

    /// Strings whose byte length straddles [`MESSAGE_BYTE_CAP`], built from
    /// an ASCII filler plus a tail mixing 1–4 byte chars, so the cut point
    /// often lands mid-character rather than neatly between chars.
    fn near_cap_string() -> impl Strategy<Value = String> {
        let tail_char = prop_oneof![
            4 => Just('a'),
            2 => Just('é'),
            2 => Just('€'),
            1 => Just('😀'),
        ];
        proptest::collection::vec(tail_char, 0..48).prop_map(|tail| {
            let mut s = "a".repeat(MESSAGE_BYTE_CAP - 24);
            s.extend(tail);
            s
        })
    }

    /// A tricky-but-`\n`-free body, for building inputs with a controlled
    /// run of trailing newlines on top.
    fn body_no_trailing_lf() -> impl Strategy<Value = String> {
        tricky_string(32).prop_map(|s| s.trim_end_matches('\n').to_owned())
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

    #[test]
    fn token_examples() {
        assert_eq!(token_escape(""), "-");
        assert_eq!(token_escape("a b\tc\u{a0}d"), "a_b_c_d");
        assert_eq!(token_escape("x\x1by"), "x\\x1by");
        assert_eq!(
            display_target("tililix::terminal_widget::imp"),
            "tililix::terminal_widget"
        );
        assert_eq!(display_target("::imp"), "-");
        assert_eq!(display_target("gtk"), "gtk");
    }

    #[test]
    fn cap_examples() {
        assert_eq!(cap16k("short"), ("short", 0));
        let exact = "a".repeat(MESSAGE_BYTE_CAP);
        assert_eq!(cap16k(&exact), (exact.as_str(), 0));
        let over = format!("{}é", "a".repeat(MESSAGE_BYTE_CAP - 1));
        let (kept, cut) = cap16k(&over);
        assert_eq!((kept.len(), cut), (MESSAGE_BYTE_CAP - 1, 2));
        assert_eq!(trim_trailing_lf("a\r\n\n"), "a\r");
        assert_eq!(trim_trailing_lf("\n"), "");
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

        #[test]
        fn displayed_target_is_one_token(input in tricky_string(64)) {
            for token in [token_escape(&input), display_target(&input)] {
                prop_assert!(!token.is_empty());
                prop_assert!(
                    !token.chars().any(|c| c.is_whitespace() || forbidden(c)),
                    "{token:?}"
                );
            }
        }

        #[test]
        fn cap16k_respects_byte_boundary(msg in near_cap_string()) {
            let (kept, cut) = cap16k(&msg);
            prop_assert!(kept.len() <= MESSAGE_BYTE_CAP);
            prop_assert_eq!(kept.len() + cut, msg.len());
            prop_assert!(msg.starts_with(kept));
            if msg.len() <= MESSAGE_BYTE_CAP {
                prop_assert_eq!(cut, 0);
                prop_assert_eq!(kept, msg.as_str());
            } else {
                // `kept` is maximal: the next char (if any) would not fit.
                if let Some(next) = msg[kept.len()..].chars().next() {
                    prop_assert!(kept.len() + next.len_utf8() > MESSAGE_BYTE_CAP);
                }
            }
        }

        #[test]
        fn trim_trailing_lf_strips_exactly_the_trailing_run(
            body in body_no_trailing_lf(),
            lf_count in 0usize..20,
        ) {
            let input = format!("{body}{}", "\n".repeat(lf_count));
            prop_assert_eq!(trim_trailing_lf(&input), body.as_str());
        }

        #[test]
        fn trim_trailing_lf_never_ends_with_lf(input in tricky_string(64)) {
            prop_assert!(!trim_trailing_lf(&input).ends_with('\n'));
        }
    }
}
