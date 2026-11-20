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

/// Whether a list-file line names `desktop_id`: trimmed, optional `+`/`-` prefix, optional `:action` suffix.
///
/// An empty `desktop_id` names nothing, so blank lines are never matched.
pub fn names_entry(line: &str, desktop_id: &str) -> bool {
    if desktop_id.is_empty() {
        return false;
    }
    let trimmed = line.trim();
    let entry = trimmed.strip_prefix(['+', '-']).unwrap_or(trimmed);
    entry.split(':').next() == Some(desktop_id)
}

/// `text` without the lines that name `desktop_id`; every other byte is kept as is.
pub fn remove_entry(text: &str, desktop_id: &str) -> String {
    text.split_inclusive('\n')
        .filter(|line| !names_entry(line, desktop_id))
        .collect()
}

/// `text` with `desktop_id` as its first line and every other line kept in order.
///
/// Any earlier mention (`+`, `-`, `:action`) is dropped first. The new line uses the file's
/// line ending (CRLF when the text has one) and the file's trailing-newline state is kept,
/// so applying it twice changes nothing.
pub fn make_first(text: &str, desktop_id: &str) -> String {
    let eol = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let mut out = String::with_capacity(text.len() + desktop_id.len() + 2);
    out.push_str(desktop_id);
    out.push_str(eol);
    out.push_str(&remove_entry(text, desktop_id));
    if !text.is_empty() && !text.ends_with('\n') {
        if let Some(kept) = out.strip_suffix(eol).map(str::len) {
            out.truncate(kept);
        }
    }
    out
}

/// Whether the first line of `xdg-terminal-exec --print-id` (trimmed, `:action` stripped) is `desktop_id`.
pub fn print_id_matches(print_id_output: &str, desktop_id: &str) -> bool {
    if desktop_id.is_empty() {
        return false;
    }
    let first = print_id_output.lines().next().unwrap_or("").trim();
    first.split(':').next() == Some(desktop_id)
}

/// Last path component of `path`.
fn basename(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

/// Whether the program in `exec` (its first word) has the same basename as `exe`.
///
/// Cinnamon stores a command line, the desktop entry an executable; both name the same
/// program with or without a directory. An empty basename never matches.
pub fn exec_matches(exec: &str, exe: &str) -> bool {
    let wanted = basename(exe.trim());
    let first = exec.split_whitespace().next().unwrap_or("");
    !wanted.is_empty() && basename(first) == wanted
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

    const ID: &str = "bi.cono.tililix.Tililix.desktop";

    #[test]
    fn a_line_names_an_entry_through_prefixes_and_actions() {
        for line in [
            ID,
            "  bi.cono.tililix.Tililix.desktop  ",
            "+bi.cono.tililix.Tililix.desktop",
            "-bi.cono.tililix.Tililix.desktop",
            "bi.cono.tililix.Tililix.desktop:new-window",
            "+bi.cono.tililix.Tililix.desktop:new-window\r\n",
            "bi.cono.tililix.Tililix.desktop\r",
        ] {
            assert!(names_entry(line, ID), "{line:?}");
        }
        for line in [
            "",
            "   ",
            "# bi.cono.tililix.Tililix.desktop",
            "other.bi.cono.tililix.Tililix.desktop",
            "bi.cono.tililix.Tililix.desktop.bak",
            "bi.cono.tililix.Tililix",
            "--bi.cono.tililix.Tililix.desktop",
            "x:bi.cono.tililix.Tililix.desktop",
            "org.gnome.Ptyxis.desktop",
        ] {
            assert!(!names_entry(line, ID), "{line:?}");
        }
        assert!(!names_entry("", ""), "an empty id names nothing, not blank lines");
        assert!(!names_entry("a.desktop", ""));
    }

    #[test]
    fn make_first_prepends_and_keeps_everything_else() {
        let cases: [(&str, &str); 16] = [
            ("", "ID\n"),
            ("foo.desktop\n", "ID\nfoo.desktop\n"),
            ("foo.desktop", "ID\nfoo.desktop"),
            ("# c\n\nfoo.desktop\n", "ID\n# c\n\nfoo.desktop\n"),
            ("# only a comment\n", "ID\n# only a comment\n"),
            ("\n\n", "ID\n\n\n"),
            ("foo.desktop\nID\nbar.desktop\n", "ID\nfoo.desktop\nbar.desktop\n"),
            ("foo.desktop\nID", "ID\nfoo.desktop"),
            ("ID", "ID"),
            ("ID\nID\n", "ID\n"),
            ("-ID\nfoo.desktop\n", "ID\nfoo.desktop\n"),
            ("+ID\n", "ID\n"),
            ("ID:new-window\nfoo.desktop\n", "ID\nfoo.desktop\n"),
            ("+a.desktop\n-b.desktop\n", "ID\n+a.desktop\n-b.desktop\n"),
            ("# c\r\nfoo.desktop\r\n", "ID\r\n# c\r\nfoo.desktop\r\n"),
            ("a.desktop\r\nID", "ID\r\na.desktop"),
        ];
        for (input, want) in cases {
            let input = input.replace("ID", ID);
            let want = want.replace("ID", ID);
            assert_eq!(make_first(&input, ID), want, "input {input:?}");
        }
    }

    #[test]
    fn make_first_never_touches_look_alikes() {
        let text = format!("# {ID}\nother.{ID}\n{ID}.bak\n");
        assert_eq!(make_first(&text, ID), format!("{ID}\n{text}"));
    }

    #[test]
    fn make_first_is_idempotent() {
        for input in [
            "",
            "a.desktop\n",
            "a.desktop",
            "# c\r\na.desktop\r\n",
            "a\nBID\r\nb\n",
            "-BID\n\n\n+BID:x",
            "BID",
        ] {
            let input = input.replace("BID", ID);
            let once = make_first(&input, ID);
            assert_eq!(make_first(&once, ID), once, "input {input:?}");
        }
    }

    #[test]
    fn remove_entry_drops_every_line_naming_it_and_nothing_else() {
        let text = format!("# c\r\n{ID}\r\nfoo.desktop\r\n-{ID}\r\n{ID}:new-window\r\nbar");
        assert_eq!(remove_entry(&text, ID), "# c\r\nfoo.desktop\r\nbar");
        for untouched in ["", "a.desktop", "a\r\nb\n\n", "# x\n+y.desktop\n-z.desktop"] {
            assert_eq!(remove_entry(untouched, ID), untouched);
        }
        assert_eq!(remove_entry(&format!("{ID}\n"), ID), "");
    }

    #[test]
    fn make_first_then_remove_entry_restores_the_original_when_it_named_nothing() {
        for original in ["", "a.desktop\n", "# c\r\n\r\nb.desktop", "-x.desktop\n"] {
            let written = make_first(original, ID);
            assert_eq!(remove_entry(&written, ID), original, "{original:?}");
        }
    }

    #[test]
    fn print_id_reports_us_only_on_its_first_line() {
        for out in [
            "bi.cono.tililix.Tililix.desktop\n",
            "bi.cono.tililix.Tililix.desktop",
            "  bi.cono.tililix.Tililix.desktop \r\n",
            "bi.cono.tililix.Tililix.desktop:new-window\n",
            "bi.cono.tililix.Tililix.desktop\nsecond line\n",
        ] {
            assert!(print_id_matches(out, ID), "{out:?}");
        }
        for out in [
            "",
            "\n",
            "\nbi.cono.tililix.Tililix.desktop\n",
            "org.gnome.Ptyxis.desktop\nbi.cono.tililix.Tililix.desktop\n",
            "bi.cono.tililix.Tililix.desktop.bak\n",
            "x bi.cono.tililix.Tililix.desktop\n",
        ] {
            assert!(!print_id_matches(out, ID), "{out:?}");
        }
        assert!(!print_id_matches("\n", ""));
    }

    #[test]
    fn exec_matches_compares_the_program_basename() {
        assert!(exec_matches("tililix", "tililix"));
        assert!(exec_matches("/usr/bin/tililix --flag", "tililix"));
        assert!(exec_matches("tililix", "/opt/t/tililix"));
        assert!(exec_matches("  /a/tililix  ", "/b/tililix"));
        assert!(!exec_matches("tililix-nightly", "tililix"));
        assert!(!exec_matches("xtililix", "tililix"));
        assert!(!exec_matches("gnome-terminal", "tililix"));
        assert!(!exec_matches("", "tililix"));
        assert!(!exec_matches("tililix", ""));
        assert!(!exec_matches("tililix", "/opt/"), "empty basename never matches");
        assert!(!exec_matches("/", "/"));
    }
}
