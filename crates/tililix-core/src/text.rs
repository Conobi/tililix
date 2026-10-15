//! Untrusted text (link targets, clipboard previews) made safe to show:
//! every character that could reorder, hide or restyle what the user reads is
//! written out as an escape. GTK-free.

use std::fmt::Write;

/// How [`escape_for_display`] writes what it escapes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EscapeMode {
    /// One line (link pills, link dialogs): every escaped character, line
    /// feed included, as `\u{XXXX}`.
    Inline,
    /// A multi-line preview (clipboard dialogs): line feeds kept, C0, DEL
    /// and C1 as `\xNN`, the rest of the escaped set as `\u{XXXX}`.
    Preview,
}

/// `s` with every character of the escaped set written as an escape (see
/// [`EscapeMode`]); other text is kept, except `\`, doubled in both modes so
/// text cannot fake an escape. The set: controls (C0, DEL, C1), bidi
/// controls, U+2028/U+2029, every format character (general category Cf) and
/// the invisible default-ignorables U+034F, U+115F, U+1160, U+3164, U+FFA0
/// and U+E0000–U+E007F. Stable: link pills, link dialogs and clipboard
/// previews all show untrusted text through it.
pub fn escape_for_display(s: &str, mode: EscapeMode) -> String {
    let mut out = String::with_capacity(s.len());
    push_escaped(&mut out, s, mode);
    out
}

/// [`escape_for_display`] appended to `out`, for callers that reuse a buffer.
pub fn push_escaped(out: &mut String, s: &str, mode: EscapeMode) {
    for c in s.chars() {
        // Writing to a String cannot fail.
        match mode {
            _ if c == '\\' => out.push_str("\\\\"),
            EscapeMode::Preview if c == '\n' => out.push('\n'),
            EscapeMode::Preview if c.is_control() => {
                let _ = write!(out, "\\x{:02X}", u32::from(c));
            }
            _ if is_escaped(c) => {
                let _ = write!(out, "\\u{{{:04X}}}", u32::from(c));
            }
            _ => out.push(c),
        }
    }
}

/// Whether `c` is in [`escape_for_display`]'s escaped set.
fn is_escaped(c: char) -> bool {
    c.is_control()
        || matches!(
            c,
            '\u{2028}'
                | '\u{2029}'
                | '\u{034F}'
                | '\u{115F}'
                | '\u{1160}'
                | '\u{3164}'
                | '\u{FFA0}'
                | '\u{E0000}'..='\u{E007F}'
        )
        || is_format(c)
}

/// General category `Cf` (Unicode 16): the bidi controls, zero-width
/// characters, the BOM, soft hyphen, tags and other invisible formatting.
pub(crate) fn is_format(c: char) -> bool {
    matches!(
        c,
        '\u{00AD}'
            | '\u{0600}'..='\u{0605}'
            | '\u{061C}'
            | '\u{06DD}'
            | '\u{070F}'
            | '\u{0890}'..='\u{0891}'
            | '\u{08E2}'
            | '\u{180E}'
            | '\u{200B}'..='\u{200F}'
            | '\u{202A}'..='\u{202E}'
            | '\u{2060}'..='\u{2064}'
            | '\u{2066}'..='\u{206F}'
            | '\u{FEFF}'
            | '\u{FFF9}'..='\u{FFFB}'
            | '\u{110BD}'
            | '\u{110CD}'
            | '\u{13430}'..='\u{1343F}'
            | '\u{1BCA0}'..='\u{1BCA3}'
            | '\u{1D173}'..='\u{1D17A}'
            | '\u{E0001}'
            | '\u{E0020}'..='\u{E007F}'
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Controls by hand: (character, Inline, Preview).
    const CONTROLS: &[(char, &str, &str)] = &[
        ('\u{0}', "\\u{0000}", "\\x00"),
        ('\t', "\\u{0009}", "\\x09"),
        ('\n', "\\u{000A}", "\n"),
        ('\r', "\\u{000D}", "\\x0D"),
        ('\u{1B}', "\\u{001B}", "\\x1B"),
        ('\u{1F}', "\\u{001F}", "\\x1F"),
        ('\u{7F}', "\\u{007F}", "\\x7F"),
        ('\u{80}', "\\u{0080}", "\\x80"),
        ('\u{85}', "\\u{0085}", "\\x85"),
        ('\u{9F}', "\\u{009F}", "\\x9F"),
    ];

    /// Bidi controls, separators, format characters and invisible
    /// default-ignorables by hand, with the escape both modes write.
    const INVISIBLE: &[(char, &str)] = &[
        ('\u{AD}', "\\u{00AD}"),
        ('\u{34F}', "\\u{034F}"),
        ('\u{600}', "\\u{0600}"),
        ('\u{601}', "\\u{0601}"),
        ('\u{602}', "\\u{0602}"),
        ('\u{603}', "\\u{0603}"),
        ('\u{604}', "\\u{0604}"),
        ('\u{605}', "\\u{0605}"),
        ('\u{61C}', "\\u{061C}"),
        ('\u{6DD}', "\\u{06DD}"),
        ('\u{70F}', "\\u{070F}"),
        ('\u{890}', "\\u{0890}"),
        ('\u{891}', "\\u{0891}"),
        ('\u{8E2}', "\\u{08E2}"),
        ('\u{115F}', "\\u{115F}"),
        ('\u{1160}', "\\u{1160}"),
        ('\u{180E}', "\\u{180E}"),
        ('\u{200B}', "\\u{200B}"),
        ('\u{200C}', "\\u{200C}"),
        ('\u{200D}', "\\u{200D}"),
        ('\u{200E}', "\\u{200E}"),
        ('\u{200F}', "\\u{200F}"),
        ('\u{2028}', "\\u{2028}"),
        ('\u{2029}', "\\u{2029}"),
        ('\u{202A}', "\\u{202A}"),
        ('\u{202B}', "\\u{202B}"),
        ('\u{202C}', "\\u{202C}"),
        ('\u{202D}', "\\u{202D}"),
        ('\u{202E}', "\\u{202E}"),
        ('\u{2060}', "\\u{2060}"),
        ('\u{2061}', "\\u{2061}"),
        ('\u{2062}', "\\u{2062}"),
        ('\u{2063}', "\\u{2063}"),
        ('\u{2064}', "\\u{2064}"),
        ('\u{2066}', "\\u{2066}"),
        ('\u{2067}', "\\u{2067}"),
        ('\u{2068}', "\\u{2068}"),
        ('\u{2069}', "\\u{2069}"),
        ('\u{206A}', "\\u{206A}"),
        ('\u{206B}', "\\u{206B}"),
        ('\u{206C}', "\\u{206C}"),
        ('\u{206D}', "\\u{206D}"),
        ('\u{206E}', "\\u{206E}"),
        ('\u{206F}', "\\u{206F}"),
        ('\u{3164}', "\\u{3164}"),
        ('\u{FEFF}', "\\u{FEFF}"),
        ('\u{FFA0}', "\\u{FFA0}"),
        ('\u{FFF9}', "\\u{FFF9}"),
        ('\u{FFFA}', "\\u{FFFA}"),
        ('\u{FFFB}', "\\u{FFFB}"),
        ('\u{110BD}', "\\u{110BD}"),
        ('\u{110CD}', "\\u{110CD}"),
        ('\u{13430}', "\\u{13430}"),
        ('\u{13431}', "\\u{13431}"),
        ('\u{13432}', "\\u{13432}"),
        ('\u{13433}', "\\u{13433}"),
        ('\u{13434}', "\\u{13434}"),
        ('\u{13435}', "\\u{13435}"),
        ('\u{13436}', "\\u{13436}"),
        ('\u{13437}', "\\u{13437}"),
        ('\u{13438}', "\\u{13438}"),
        ('\u{13439}', "\\u{13439}"),
        ('\u{1343A}', "\\u{1343A}"),
        ('\u{1343B}', "\\u{1343B}"),
        ('\u{1343C}', "\\u{1343C}"),
        ('\u{1343D}', "\\u{1343D}"),
        ('\u{1343E}', "\\u{1343E}"),
        ('\u{1343F}', "\\u{1343F}"),
        ('\u{1BCA0}', "\\u{1BCA0}"),
        ('\u{1BCA1}', "\\u{1BCA1}"),
        ('\u{1BCA2}', "\\u{1BCA2}"),
        ('\u{1BCA3}', "\\u{1BCA3}"),
        ('\u{1D173}', "\\u{1D173}"),
        ('\u{1D174}', "\\u{1D174}"),
        ('\u{1D175}', "\\u{1D175}"),
        ('\u{1D176}', "\\u{1D176}"),
        ('\u{1D177}', "\\u{1D177}"),
        ('\u{1D178}', "\\u{1D178}"),
        ('\u{1D179}', "\\u{1D179}"),
        ('\u{1D17A}', "\\u{1D17A}"),
        ('\u{E0000}', "\\u{E0000}"),
        ('\u{E0001}', "\\u{E0001}"),
        ('\u{E0020}', "\\u{E0020}"),
        ('\u{E0041}', "\\u{E0041}"),
        ('\u{E007F}', "\\u{E007F}"),
    ];

    #[test]
    fn every_listed_character_is_escaped_in_both_modes() {
        for &(c, inline, preview) in CONTROLS {
            let s = c.to_string();
            assert_eq!(
                escape_for_display(&s, EscapeMode::Inline),
                inline,
                "U+{:04X}",
                u32::from(c)
            );
            assert_eq!(
                escape_for_display(&s, EscapeMode::Preview),
                preview,
                "U+{:04X}",
                u32::from(c)
            );
        }
        for &(c, escaped) in INVISIBLE {
            for mode in [EscapeMode::Inline, EscapeMode::Preview] {
                assert_eq!(
                    escape_for_display(&c.to_string(), mode),
                    escaped,
                    "U+{:04X} {mode:?}",
                    u32::from(c)
                );
            }
        }
    }

    #[test]
    fn other_text_is_kept() {
        for kept in [
            "a b",
            "é",
            "中文",
            "😀",
            "e\u{301}",
            "https://例え.jp/ü?q=%20#x",
        ] {
            for mode in [EscapeMode::Inline, EscapeMode::Preview] {
                assert_eq!(escape_for_display(kept, mode), kept, "{kept:?} {mode:?}");
            }
        }
    }

    /// Adversary: text already shaped like an escape cannot pass for one, and
    /// a disguised target reads as escapes.
    #[test]
    fn disguised_text_reads_as_escapes() {
        for mode in [EscapeMode::Inline, EscapeMode::Preview] {
            assert_eq!(
                escape_for_display("a\\u{202E}b", mode),
                "a\\\\u{202E}b",
                "{mode:?}"
            );
        }
        assert_eq!(
            escape_for_display("https://evil\u{202E}gpj.example/", EscapeMode::Inline),
            "https://evil\\u{202E}gpj.example/"
        );
        assert_eq!(
            escape_for_display("one\ntwo\u{1B}[31m\u{200D}", EscapeMode::Preview),
            "one\ntwo\\x1B[31m\\u{200D}"
        );
        let mut out = String::from("> ");
        push_escaped(&mut out, "\u{2066}x", EscapeMode::Inline);
        assert_eq!(out, "> \\u{2066}x");
    }
}
