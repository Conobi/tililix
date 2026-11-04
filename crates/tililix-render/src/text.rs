//! Untrusted text (font names, shader driver logs, file names) made safe to show as plain
//! text in widgets and logs.

/// `raw` without control (Cc) or format (Cf) characters, except the joiners ZWNJ and ZWJ:
/// C0/C1 bytes, escape sequences' ESC, bidi embeddings, overrides, isolates and marks and
/// invisible characters cannot reorder, hide or inject anything around it. The joiners only
/// pick glyph forms, which emoji ZWJ sequences and Persian and Indic names need; a value's
/// direction inside a sentence is set by the FSI…PDI isolation the GUI adds around it. A
/// joiner with nothing kept before it joins nothing and goes too, so text made only of
/// invisible characters still comes out empty. Markup is not escaped: show the result as
/// plain text.
pub fn display_safe(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for c in raw.chars() {
        let kept = if is_joiner(c) {
            !out.is_empty()
        } else {
            !c.is_control() && !is_format(c)
        };
        if kept {
            out.push(c);
        }
    }
    out
}

/// ZWNJ U+200C or ZWJ U+200D.
fn is_joiner(c: char) -> bool {
    matches!(c, '\u{200C}' | '\u{200D}')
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

    #[test]
    fn joiners_stay_in_emoji_sequences_and_names() {
        let family = "\u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467}";
        let rainbow_flag = "\u{1F3F3}\u{FE0F}\u{200D}\u{1F308}";
        let persian = "\u{645}\u{6CC}\u{200C}\u{634}\u{648}\u{62F}";
        let malayalam_chillu = "\u{D28}\u{D4D}\u{200D}";
        for text in [family, rainbow_flag, persian, malayalam_chillu] {
            assert_eq!(display_safe(text), text);
        }
        assert_eq!(
            display_safe("\u{200D}\u{202E}\u{200C}\u{200D}"),
            "",
            "leading joiners join nothing"
        );
    }

    /// Adversary: everything that can reorder or hide text goes, around kept joiners.
    #[test]
    fn every_other_control_and_format_character_is_still_dropped() {
        let hostile = [
            '\u{1b}',
            '\u{7}',
            '\u{0}',
            '\u{7F}',
            '\u{85}',
            '\u{9B}',
            '\u{9F}',
            '\u{200B}',
            '\u{200E}',
            '\u{200F}',
            '\u{202A}',
            '\u{202B}',
            '\u{202C}',
            '\u{202D}',
            '\u{202E}',
            '\u{2066}',
            '\u{2067}',
            '\u{2068}',
            '\u{2069}',
            '\u{61C}',
            '\u{2060}',
            '\u{FEFF}',
            '\u{AD}',
            '\u{E0001}',
        ];
        for c in hostile {
            let raw = format!("a{c}\u{200D}b\u{200C}{c}c");
            assert_eq!(
                display_safe(&raw),
                "a\u{200D}b\u{200C}c",
                "U+{:04X}",
                c as u32
            );
        }
    }
}
