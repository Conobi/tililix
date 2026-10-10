//! Untrusted text (font names, shader driver logs, file names) made safe to show as plain
//! text in widgets and logs.

/// `raw` without control (Cc) or format (Cf) characters: C0/C1 bytes, escape sequences' ESC,
/// bidi overrides and isolates and invisible characters cannot reorder, hide or inject
/// anything around it. Markup is not escaped: show the result as plain text.
pub fn display_safe(raw: &str) -> String {
    raw.chars()
        .filter(|&c| !c.is_control() && !is_format(c))
        .collect()
}

/// Unicode general category Cf (format), as of Unicode 16; std has no category lookup.
const FORMAT_RANGES: &[(char, char)] = &[
    ('\u{AD}', '\u{AD}'),
    ('\u{600}', '\u{605}'),
    ('\u{61C}', '\u{61C}'),
    ('\u{6DD}', '\u{6DD}'),
    ('\u{70F}', '\u{70F}'),
    ('\u{890}', '\u{891}'),
    ('\u{8E2}', '\u{8E2}'),
    ('\u{180E}', '\u{180E}'),
    ('\u{200B}', '\u{200F}'),
    ('\u{202A}', '\u{202E}'),
    ('\u{2060}', '\u{2064}'),
    ('\u{2066}', '\u{206F}'),
    ('\u{FEFF}', '\u{FEFF}'),
    ('\u{FFF9}', '\u{FFFB}'),
    ('\u{110BD}', '\u{110BD}'),
    ('\u{110CD}', '\u{110CD}'),
    ('\u{13430}', '\u{1343F}'),
    ('\u{1BCA0}', '\u{1BCA3}'),
    ('\u{1D173}', '\u{1D17A}'),
    ('\u{E0001}', '\u{E0001}'),
    ('\u{E0020}', '\u{E007F}'),
];

/// Whether `c` is a format character (Cf): invisible, may change how nearby text displays.
fn is_format(c: char) -> bool {
    FORMAT_RANGES.iter().any(|&(lo, hi)| (lo..=hi).contains(&c))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Adversary: a bidi override, C0 bytes, an escape sequence and C1 controls.
    #[test]
    fn controls_and_format_characters_are_dropped() {
        assert_eq!(
            display_safe("a\u{202E}b\u{7}c\u{1b}[31md\u{9b}e\u{2066}f\u{200B}g\n\t"),
            "abc[31mdefg"
        );
        assert_eq!(
            display_safe("caf\u{E9} \u{65E5}\u{1F600} <b>x</b>"),
            "caf\u{E9} \u{65E5}\u{1F600} <b>x</b>",
            "letters, emoji and markup characters stay"
        );
    }
}
