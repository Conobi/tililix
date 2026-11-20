//! Pure rules for making Tililix the system's default terminal.

/// Name of the generic list file, in `$XDG_CONFIG_HOME`.
pub const LIST_FILE: &str = "xdg-terminals.list";
/// Largest list file we read or write; bigger is refused, never truncated.
pub const MAX_LIST_BYTES: usize = 64 * 1024;
/// Longest KDE/Cinnamon value we capture or restore.
pub const MAX_VALUE_BYTES: usize = 256;

const LIST_SUFFIX: &str = "-xdg-terminals.list";
const MAX_ID_BYTES: usize = 255;
const MAX_TOKEN_BYTES: usize = 64;

/// Whether `id` is a reverse-DNS application id (`^[A-Za-z][A-Za-z0-9_]*(\.[A-Za-z0-9_-]+)+$`, at most 255 bytes).
///
/// Hand-written rather than a regex: `$` would accept a trailing newline.
pub fn valid_app_id(id: &str) -> bool {
    if id.len() > MAX_ID_BYTES {
        return false;
    }
    let mut segments = id.split('.');
    let first = segments.next().unwrap_or("");
    let mut chars = first.chars();
    let head_ok = chars.next().is_some_and(|c| c.is_ascii_alphabetic());
    if !head_ok || !chars.all(|c| c.is_ascii_alphanumeric() || c == '_') {
        return false;
    }
    let mut rest = 0;
    for segment in segments {
        let ok = !segment.is_empty()
            && segment
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
        if !ok {
            return false;
        }
        rest += 1;
    }
    rest > 0
}

/// Whether `value` may be stored or passed to a program: one line, no control character, at most [`MAX_VALUE_BYTES`].
///
/// The empty string is valid (an empty KDE key is a real value).
pub fn valid_value(value: &str) -> bool {
    value.len() <= MAX_VALUE_BYTES && !value.chars().any(char::is_control)
}

/// Whether `token` is a safe `$XDG_CURRENT_DESKTOP` word: `^[A-Za-z0-9_-]{1,64}$`.
fn valid_token(token: &str) -> bool {
    (1..=MAX_TOKEN_BYTES).contains(&token.len())
        && token
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

/// The safe words of `$XDG_CURRENT_DESKTOP` (split on `:`), original case, first occurrence kept.
///
/// Unsafe words are skipped, never repaired: they would become part of a file name.
pub fn desktop_tokens(xdg_current_desktop: &str) -> Vec<String> {
    let mut tokens: Vec<String> = Vec::new();
    for token in xdg_current_desktop.split(':').filter(|t| valid_token(t)) {
        if !tokens.iter().any(|t| t == token) {
            tokens.push(token.to_owned());
        }
    }
    tokens
}

/// File names, in `$XDG_CONFIG_HOME`, that `xdg-terminal-exec` reads: [`LIST_FILE`] first, then one per desktop token.
///
/// Tokens are lowercased (`KDE` → `kde-xdg-terminals.list`); a token that is not a safe word is skipped.
pub fn list_file_names(tokens: &[String]) -> Vec<String> {
    let mut names = vec![LIST_FILE.to_owned()];
    for token in tokens.iter().filter(|t| valid_token(t)) {
        let name = format!("{}{LIST_SUFFIX}", token.to_ascii_lowercase());
        if !names.contains(&name) {
            names.push(name);
        }
    }
    names
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn app_ids_follow_the_reverse_dns_rule() {
        for good in [
            "bi.cono.tililix.Tililix",
            "bi.cono.tililix.Tililix.Test-1",
            "a.b",
            "A_b.c-d",
        ] {
            assert!(valid_app_id(good), "{good}");
        }
        let longest = format!("a.{}", "b".repeat(253));
        assert_eq!(longest.len(), 255);
        assert!(valid_app_id(&longest));
        assert!(!valid_app_id(&format!("{longest}b")), "256 bytes");
        for bad in [
            "",
            "tililix",
            "1a.b",
            ".a.b",
            "a..b",
            "a.b.",
            "a.b\n",
            "a.b\0",
            "a b.c",
            "a/b.c",
            "a.b/c",
            "a.b c",
            "..",
            "a-b.c",
            "é.b",
            "a.é",
        ] {
            assert!(!valid_app_id(bad), "{bad:?}");
        }
    }

    #[test]
    fn values_are_one_short_printable_line() {
        for good in ["", "konsole", "org.kde.konsole.desktop", "-e", "naïve terminal"] {
            assert!(valid_value(good), "{good:?}");
        }
        assert!(valid_value(&"a".repeat(256)));
        assert!(!valid_value(&"a".repeat(257)));
        for bad in ["a\nb", "a\rb", "a\0b", "a\x1bb", "a\x7fb", "a\u{85}b"] {
            assert!(!valid_value(bad), "{bad:?}");
        }
    }

    #[test]
    fn desktop_tokens_keep_only_safe_names_in_order() {
        assert_eq!(desktop_tokens("GNOME:ubuntu:GNOME"), ["GNOME", "ubuntu"]);
        assert_eq!(desktop_tokens("X-Cinnamon"), ["X-Cinnamon"]);
        assert_eq!(desktop_tokens("KDE:a/b:..:x y:a\0b:a\nb::é"), ["KDE"]);
        assert_eq!(desktop_tokens(""), Vec::<String>::new());
        let sixty_four = "a".repeat(64);
        let sixty_five = "a".repeat(65);
        assert_eq!(
            desktop_tokens(&format!("{sixty_five}:{sixty_four}")),
            [sixty_four.as_str()]
        );
    }

    #[test]
    fn list_file_names_start_with_the_generic_file_and_lowercase_tokens() {
        let tokens = |t: &[&str]| t.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(list_file_names(&[]), ["xdg-terminals.list"]);
        assert_eq!(
            list_file_names(&tokens(&["KDE", "GNOME", "kde"])),
            [
                "xdg-terminals.list",
                "kde-xdg-terminals.list",
                "gnome-xdg-terminals.list"
            ]
        );
        assert_eq!(
            list_file_names(&tokens(&["../x", "a/b", "", "ok"])),
            ["xdg-terminals.list", "ok-xdg-terminals.list"],
            "unsafe tokens never reach a file name"
        );
    }
}
