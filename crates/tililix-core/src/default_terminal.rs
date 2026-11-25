//! Pure rules for making Tililix the system's default terminal.

use sha2::{Digest, Sha256};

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

/// Whether `text` (a list file) chooses `desktop_id`: a line naming it that is not a `-`
/// exclusion. Without such a line `xdg-terminal-exec` may still print the id, picked from every
/// installed terminal, which no desktop shortcut or file manager follows.
pub fn lists_entry(text: &str, desktop_id: &str) -> bool {
    text.lines()
        .any(|line| !line.trim_start().starts_with('-') && names_entry(line, desktop_id))
}

/// `text` without the lines that name `desktop_id`; every other byte is kept as is.
pub fn remove_entry(text: &str, desktop_id: &str) -> String {
    text.split_inclusive('\n')
        .filter(|line| !names_entry(line, desktop_id))
        .collect()
}

/// `text` without its first line that names `desktop_id`; later mentions (a user's own `-id`
/// or `+id`) and every other byte are kept as is.
pub fn remove_first_entry(text: &str, desktop_id: &str) -> String {
    let mut removed = false;
    text.split_inclusive('\n')
        .filter(|line| {
            let ours = !removed && names_entry(line, desktop_id);
            removed |= ours;
            !ours
        })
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

/// The desktop entry id on the first line of `xdg-terminal-exec --print-id` (trimmed, `:action`
/// stripped); `None` for anything else, such as the test-mode text of a version that has no
/// `--print-id`. An id ends in `.desktop` and holds no whitespace.
pub fn print_id_entry(print_id_output: &str) -> Option<&str> {
    let first = print_id_output.lines().next().unwrap_or("").trim();
    let id = first.split(':').next()?;
    (id.ends_with(".desktop") && !id.contains(char::is_whitespace)).then_some(id)
}

/// Whether the first line of `xdg-terminal-exec --print-id` (see [`print_id_entry`]) is `desktop_id`.
pub fn print_id_matches(print_id_output: &str, desktop_id: &str) -> bool {
    !desktop_id.is_empty() && print_id_entry(print_id_output) == Some(desktop_id)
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

const STATE_HEADER: &str = "tililix-default-terminal 1";
/// Footer of the state file: a file cut anywhere lacks it and decodes to nothing.
const STATE_FOOTER: &str = "end\n";
/// Upper bound on a whole state file; list files alone cannot exceed it for any plausible desktop.
const MAX_STATE_BYTES: usize = 4 * 1024 * 1024;

/// SHA-256 of `bytes`.
fn sha256(bytes: &[u8]) -> [u8; 32] {
    let mut out = [0u8; 32];
    out.copy_from_slice(&Sha256::digest(bytes));
    out
}

/// A value a backend held before we changed it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Prior {
    /// The key did not exist; restoring deletes it.
    Unset,
    /// The key held this value; restoring writes it back.
    Value(String),
}

/// What one list file held before we wrote it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListPrior {
    /// One of [`list_file_names`]; decoded names are re-validated.
    pub name: String,
    /// The original bytes, `None` when the file did not exist.
    pub original: Option<Vec<u8>>,
    /// SHA-256 of the bytes we wrote, to tell an untouched file from an edited one.
    pub written_sha256: [u8; 32],
}

/// Everything needed to put the previous default back; persisted in the state file.
///
/// A backend that was not written has `None` fields (or no `lists`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct State {
    pub lists: Vec<ListPrior>,
    pub kde_service: Option<Prior>,
    pub kde_application: Option<Prior>,
    pub cinnamon_exec: Option<Prior>,
    pub cinnamon_exec_arg: Option<Prior>,
    /// The GNOME Ctrl+Alt+T slot was absent before us and we added it; only then may restoring
    /// remove it. `false` also means "not recorded", as in a state file from before the field.
    pub gnome_shortcut: bool,
}

/// Whether `name` is [`LIST_FILE`] or `<lowercase safe token>-xdg-terminals.list`.
fn valid_list_name(name: &str) -> bool {
    name == LIST_FILE
        || name.strip_suffix(LIST_SUFFIX).is_some_and(|token| {
            valid_token(token) && !token.bytes().any(|b| b.is_ascii_uppercase())
        })
}

fn to_hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Lowercase hex to bytes; uppercase, odd length or any other character is `None`.
fn from_hex(text: &str) -> Option<Vec<u8>> {
    let digit = |b: u8| match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        _ => None,
    };
    if !text.len().is_multiple_of(2) {
        return None;
    }
    text.as_bytes()
        .chunks(2)
        .map(|pair| Some(digit(pair[0])? << 4 | digit(pair[1])?))
        .collect()
}

/// `unset`, `value:<v>`, or `invalid` when `<v>` would not survive a read back.
fn prior_text(prior: &Prior) -> String {
    match prior {
        Prior::Unset => "unset".to_owned(),
        Prior::Value(v) if valid_value(v) => format!("value:{v}"),
        Prior::Value(_) => "invalid".to_owned(),
    }
}

fn parse_prior(text: &str) -> Option<Prior> {
    if text == "unset" {
        return Some(Prior::Unset);
    }
    text.strip_prefix("value:")
        .filter(|v| valid_value(v))
        .map(|v| Prior::Value(v.to_owned()))
}

/// Stores `text` in `slot`; a second value for the same key is malformed.
fn set_prior(slot: &mut Option<Prior>, text: &str) -> Option<()> {
    if slot.is_some() {
        return None;
    }
    *slot = Some(parse_prior(text)?);
    Some(())
}

/// `<name> <original> <sha256 hex>`; the original is `-` (absent) or `x` plus hex.
fn parse_list(text: &str) -> Option<ListPrior> {
    let mut parts = text.split(' ');
    let (name, original, sha) = (parts.next()?, parts.next()?, parts.next()?);
    if parts.next().is_some() || !valid_list_name(name) {
        return None;
    }
    let original = if original == "-" {
        None
    } else {
        let hex = original.strip_prefix('x')?;
        if hex.len() > 2 * MAX_LIST_BYTES {
            return None;
        }
        Some(from_hex(hex)?)
    };
    let mut written_sha256 = [0u8; 32];
    if sha.len() != 64 {
        return None;
    }
    written_sha256.copy_from_slice(&from_hex(sha)?);
    Some(ListPrior {
        name: name.to_owned(),
        original,
        written_sha256,
    })
}

impl State {
    /// Adds what `other` captured and `self` lacks: backends whose fields are `None` here and
    /// list files whose name is missing here. Everything already in `self` is kept, so the
    /// oldest recorded previous state wins.
    pub fn merge_missing(&mut self, other: &State) {
        for prior in &other.lists {
            if !self.lists.iter().any(|kept| kept.name == prior.name) {
                self.lists.push(prior.clone());
            }
        }
        let slots = [
            (&mut self.kde_service, &other.kde_service),
            (&mut self.kde_application, &other.kde_application),
            (&mut self.cinnamon_exec, &other.cinnamon_exec),
            (&mut self.cinnamon_exec_arg, &other.cinnamon_exec_arg),
        ];
        for (mine, theirs) in slots {
            if mine.is_none() {
                mine.clone_from(theirs);
            }
        }
        self.gnome_shortcut |= other.gnome_shortcut;
    }

    /// Line-based `key=value` text: header `tililix-default-terminal 1`, one line per saved value or list file, footer `end`.
    ///
    /// List bytes are hex-encoded. A value failing [`valid_value`] or a name failing the list-name
    /// rule is written as `invalid`, which [`State::decode`] refuses: a hostile prior can neither
    /// inject lines nor round-trip.
    pub fn encode(&self) -> String {
        let mut out = format!("{STATE_HEADER}\n");
        for (key, prior) in [
            ("kde_service", &self.kde_service),
            ("kde_application", &self.kde_application),
            ("cinnamon_exec", &self.cinnamon_exec),
            ("cinnamon_exec_arg", &self.cinnamon_exec_arg),
        ] {
            if let Some(prior) = prior {
                out.push_str(&format!("{key}={}\n", prior_text(prior)));
            }
        }
        if self.gnome_shortcut {
            out.push_str("gnome_shortcut=added\n");
        }
        for list in &self.lists {
            if !valid_list_name(&list.name) {
                out.push_str("list=invalid\n");
                continue;
            }
            let original = match &list.original {
                None => "-".to_owned(),
                Some(bytes) => format!("x{}", to_hex(bytes)),
            };
            out.push_str(&format!(
                "list={} {original} {}\n",
                list.name,
                to_hex(&list.written_sha256)
            ));
        }
        out.push_str(STATE_FOOTER);
        out
    }

    /// The state `text` encodes, or `None` for anything malformed.
    ///
    /// Strict: wrong version, missing footer (a truncated file), unknown or duplicate key, a
    /// value failing [`valid_value`], bad or uppercase hex, a list over [`MAX_LIST_BYTES`], an
    /// unsafe list name, a carriage return, or an oversized file all mean no state.
    pub fn decode(text: &str) -> Option<State> {
        if text.len() > MAX_STATE_BYTES || text.contains('\r') {
            return None;
        }
        let rest = text.strip_prefix(STATE_HEADER)?.strip_prefix('\n')?;
        let body = rest.strip_suffix(STATE_FOOTER)?;
        if !(body.is_empty() || body.ends_with('\n')) {
            return None;
        }
        let mut state = State::default();
        for line in body.split_terminator('\n') {
            let (key, value) = line.split_once('=')?;
            match key {
                "kde_service" => set_prior(&mut state.kde_service, value)?,
                "kde_application" => set_prior(&mut state.kde_application, value)?,
                "cinnamon_exec" => set_prior(&mut state.cinnamon_exec, value)?,
                "cinnamon_exec_arg" => set_prior(&mut state.cinnamon_exec_arg, value)?,
                "gnome_shortcut" => {
                    if state.gnome_shortcut || value != "added" {
                        return None;
                    }
                    state.gnome_shortcut = true;
                }
                "list" => {
                    let list = parse_list(value)?;
                    if state.lists.iter().any(|l| l.name == list.name) {
                        return None;
                    }
                    state.lists.push(list);
                }
                _ => return None,
            }
        }
        Some(state)
    }

    /// [`State::decode`] for bytes read from disk; non-UTF-8 is no state.
    pub fn decode_bytes(bytes: &[u8]) -> Option<State> {
        std::str::from_utf8(bytes).ok().and_then(State::decode)
    }
}

/// What restoring one list file must do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ListRestore {
    /// Put these exact bytes back.
    Write(Vec<u8>),
    /// The file did not exist before us: delete it.
    Delete,
    /// Someone edited it since: apply [`remove_first_entry`] and keep their changes.
    RemoveEntry,
}

/// How to restore a list file whose present bytes are `current`.
///
/// Only a file that is still exactly what we wrote is overwritten or deleted.
pub fn list_restore(current: &[u8], prior: &ListPrior) -> ListRestore {
    if sha256(current) != prior.written_sha256 {
        return ListRestore::RemoveEntry;
    }
    match &prior.original {
        Some(bytes) => ListRestore::Write(bytes.clone()),
        None => ListRestore::Delete,
    }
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
            "", "tililix", "1a.b", ".a.b", "a..b", "a.b.", "a.b\n", "a.b\0", "a b.c", "a/b.c",
            "a.b/c", "a.b c", "..", "a-b.c", "é.b", "a.é",
        ] {
            assert!(!valid_app_id(bad), "{bad:?}");
        }
    }

    #[test]
    fn values_are_one_short_printable_line() {
        for good in [
            "",
            "konsole",
            "org.kde.konsole.desktop",
            "-e",
            "naïve terminal",
        ] {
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
        assert!(
            !names_entry("", ""),
            "an empty id names nothing, not blank lines"
        );
        assert!(!names_entry("a.desktop", ""));
    }

    #[test]
    fn only_a_line_that_is_not_an_exclusion_chooses_an_entry() {
        assert!(lists_entry(
            &format!("# c\r\n-a.desktop\r\n+{ID}:new-window\r\n"),
            ID
        ));
        assert!(lists_entry(&format!("a.desktop\n  {ID}"), ID));
        for text in [
            String::new(),
            format!("-{ID}\n"),
            format!("  -{ID}:x\n"),
            format!("# {ID}\n"),
            "org.gnome.Ptyxis.desktop\n".to_owned(),
        ] {
            assert!(!lists_entry(&text, ID), "{text:?}");
        }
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
            (
                "foo.desktop\nID\nbar.desktop\n",
                "ID\nfoo.desktop\nbar.desktop\n",
            ),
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
    fn remove_first_entry_drops_only_the_first_line_naming_it() {
        let text = format!("{ID}\r\nfoo.desktop\r\n-{ID}\r\n+{ID}:x\r\nbar");
        assert_eq!(
            remove_first_entry(&text, ID),
            format!("foo.desktop\r\n-{ID}\r\n+{ID}:x\r\nbar")
        );
        assert_eq!(remove_first_entry(&format!("a\n{ID}"), ID), "a\n");
        for untouched in ["", "a.desktop", "a\r\nb\n\n"] {
            assert_eq!(remove_first_entry(untouched, ID), untouched);
        }
    }

    #[test]
    fn merge_missing_keeps_what_is_there_and_adds_the_rest() {
        let list = |name: &str, byte: u8| ListPrior {
            name: name.into(),
            original: None,
            written_sha256: [byte; 32],
        };
        let mut old = State {
            lists: vec![list("xdg-terminals.list", 1)],
            kde_service: Some(Prior::Value("old".into())),
            ..State::default()
        };
        let fresh = State {
            lists: vec![
                list("xdg-terminals.list", 2),
                list("gnome-xdg-terminals.list", 2),
            ],
            kde_service: Some(Prior::Unset),
            kde_application: Some(Prior::Unset),
            cinnamon_exec: Some(Prior::Unset),
            cinnamon_exec_arg: None,
            gnome_shortcut: true,
        };
        old.merge_missing(&fresh);
        assert!(old.gnome_shortcut, "a record we lacked is added");
        old.merge_missing(&State::default());
        assert!(old.gnome_shortcut, "an empty attempt never clears it");
        assert_eq!(
            old.lists,
            [
                list("xdg-terminals.list", 1),
                list("gnome-xdg-terminals.list", 2)
            ]
        );
        assert_eq!(old.kde_service, Some(Prior::Value("old".into())));
        assert_eq!(old.kde_application, Some(Prior::Unset));
        assert_eq!(old.cinnamon_exec, Some(Prior::Unset));
        assert_eq!(old.cinnamon_exec_arg, None);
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
    fn print_id_entry_accepts_only_a_desktop_entry_id() {
        assert_eq!(print_id_entry("a.b.desktop:new\n"), Some("a.b.desktop"));
        assert_eq!(print_id_entry(" a.desktop \r\nmore"), Some("a.desktop"));
        for out in [
            "",
            "\n",
            "Command and arguments:\n  >foot<\n",
            "my terminal.desktop\n",
            "foot\n",
            ".desktop.bak\n",
        ] {
            assert_eq!(print_id_entry(out), None, "{out:?}");
        }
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
        assert!(
            !exec_matches("tililix", "/opt/"),
            "empty basename never matches"
        );
        assert!(!exec_matches("/", "/"));
    }

    fn sample() -> State {
        State {
            lists: vec![
                ListPrior {
                    name: LIST_FILE.into(),
                    original: Some(b"# keep\n-foo.desktop\n".to_vec()),
                    written_sha256: sha256(b"ID\n# keep\n"),
                },
                ListPrior {
                    name: "gnome-xdg-terminals.list".into(),
                    original: None,
                    written_sha256: sha256(b"ID\n"),
                },
                ListPrior {
                    name: "kde-xdg-terminals.list".into(),
                    original: Some(Vec::new()),
                    written_sha256: sha256(b"ID\n"),
                },
            ],
            kde_service: Some(Prior::Value("org.kde.konsole.desktop".into())),
            kde_application: Some(Prior::Unset),
            cinnamon_exec: Some(Prior::Value("gnome-terminal".into())),
            cinnamon_exec_arg: Some(Prior::Value("-x".into())),
            gnome_shortcut: true,
        }
    }

    #[test]
    fn a_state_file_from_before_the_shortcut_decodes_with_it_unrecorded() {
        let old = "tililix-default-terminal 1\ncinnamon_exec=unset\nend\n";
        let state = State::decode(old).expect("an old file still decodes");
        assert!(!state.gnome_shortcut);
        assert_eq!(state.cinnamon_exec, Some(Prior::Unset));
    }

    #[test]
    fn the_shortcut_record_is_one_exact_line() {
        let with = |line: &str| format!("tililix-default-terminal 1\n{line}end\n");
        assert!(State::decode(&with("gnome_shortcut=added\n")).is_some_and(|s| s.gnome_shortcut));
        for bad in [
            "gnome_shortcut=\n",
            "gnome_shortcut=yes\n",
            "gnome_shortcut=added \n",
            "gnome_shortcut=added\ngnome_shortcut=added\n",
        ] {
            assert_eq!(State::decode(&with(bad)), None, "{bad:?}");
        }
        let unrecorded = State::default().encode();
        assert!(!unrecorded.contains("gnome_shortcut"));
    }

    #[test]
    fn state_round_trips() {
        for state in [State::default(), sample()] {
            assert_eq!(State::decode(&state.encode()), Some(state.clone()));
        }
        let binary = State {
            lists: vec![ListPrior {
                name: LIST_FILE.into(),
                original: Some(vec![0, 255, 10, 13, 0xc3, 0x28]),
                written_sha256: [7; 32],
            }],
            ..State::default()
        };
        assert_eq!(State::decode(&binary.encode()), Some(binary.clone()));
        let empty_value = State {
            kde_service: Some(Prior::Value(String::new())),
            ..State::default()
        };
        assert_eq!(
            State::decode(&empty_value.encode()),
            Some(empty_value.clone())
        );
    }

    #[test]
    fn a_list_of_exactly_the_cap_round_trips_and_one_more_byte_is_refused() {
        let with_size = |n: usize| State {
            lists: vec![ListPrior {
                name: LIST_FILE.into(),
                original: Some(vec![b'a'; n]),
                written_sha256: [1; 32],
            }],
            ..State::default()
        };
        let at_cap = with_size(MAX_LIST_BYTES);
        assert_eq!(State::decode(&at_cap.encode()), Some(at_cap.clone()));
        assert_eq!(State::decode(&with_size(MAX_LIST_BYTES + 1).encode()), None);
    }

    #[test]
    fn a_truncated_state_file_is_no_state() {
        let encoded = sample().encode();
        assert!(encoded.is_ascii());
        for cut in 0..encoded.len() {
            assert_eq!(State::decode(&encoded[..cut]), None, "cut at {cut}");
        }
    }

    #[test]
    fn malformed_state_is_no_state() {
        let good = sample().encode();
        let bad: Vec<(&str, String)> = vec![
            ("empty", String::new()),
            (
                "future version",
                good.replace("tililix-default-terminal 1", "tililix-default-terminal 2"),
            ),
            (
                "no header",
                good.replace("tililix-default-terminal 1\n", ""),
            ),
            ("unknown key", good.replace("kde_service=", "kde_server=")),
            (
                "duplicate key",
                good.replace("end\n", "kde_service=unset\nend\n"),
            ),
            ("no equals", good.replace("end\n", "kde_service\nend\n")),
            ("blank line", good.replace("end\n", "\nend\n")),
            ("carriage return", good.replace('\n', "\r\n")),
            ("trailing data", format!("{good}kde_service=unset\n")),
            (
                "control char",
                good.replace("gnome-terminal", "gnome\u{7}terminal"),
            ),
            (
                "long value",
                good.replace("gnome-terminal", &"a".repeat(257)),
            ),
            ("bad prior tag", good.replace("value:-x", "val:-x")),
            (
                "duplicate list",
                format!(
                    "{}{}",
                    &good[..good.len() - 4],
                    &good[good.find("list=").unwrap()..]
                ),
            ),
        ];
        for (what, text) in bad {
            assert_eq!(State::decode(&text), None, "{what}");
        }
        let sha = "0".repeat(64);
        let list = |fields: &str| format!("tililix-default-terminal 1\nlist={fields}\nend\n");
        assert!(State::decode(&list(&format!("xdg-terminals.list - {sha}"))).is_some());
        for fields in [
            format!("xdg-terminals.list - {}", "0".repeat(63)),
            format!("xdg-terminals.list - {}", "0".repeat(66)),
            format!("xdg-terminals.list - {}", "G".repeat(64)),
            format!("xdg-terminals.list - {}", "A".repeat(64)),
            format!("xdg-terminals.list xabc {sha}"),
            format!("xdg-terminals.list xAB {sha}"),
            format!("xdg-terminals.list xzz {sha}"),
            format!("xdg-terminals.list x {sha} extra"),
            format!("xdg-terminals.list  {sha}"),
            format!("xdg-terminals.list {sha}"),
            format!("../evil-xdg-terminals.list - {sha}"),
            format!("Evil-xdg-terminals.list - {sha}"),
            format!("a/b-xdg-terminals.list - {sha}"),
            format!("-xdg-terminals.list - {sha}"),
            format!("other.list - {sha}"),
            format!("{}-xdg-terminals.list - {sha}", "a".repeat(65)),
            "invalid".to_owned(),
        ] {
            assert_eq!(State::decode(&list(&fields)), None, "{fields}");
        }
    }

    #[test]
    fn a_hostile_prior_cannot_inject_lines_into_the_state_file() {
        let value = State {
            kde_service: Some(Prior::Value("a\nkde_application=unset".into())),
            ..State::default()
        };
        assert_eq!(State::decode(&value.encode()), None);
        let name = State {
            lists: vec![ListPrior {
                name: "x\nkde_service=unset".into(),
                original: None,
                written_sha256: [0; 32],
            }],
            ..State::default()
        };
        assert_eq!(State::decode(&name.encode()), None);
    }

    #[test]
    fn non_utf8_state_bytes_are_no_state() {
        let encoded = sample().encode();
        assert_eq!(State::decode_bytes(encoded.as_bytes()), Some(sample()));
        let mut bytes = encoded.into_bytes();
        bytes.splice(0..0, [0xff, 0xfe]);
        assert_eq!(State::decode_bytes(&bytes), None);
        assert_eq!(State::decode_bytes(b"\xff"), None);
        assert_eq!(State::decode_bytes(b""), None);
    }

    fn prior(original: Option<&[u8]>, written: &[u8]) -> ListPrior {
        ListPrior {
            name: LIST_FILE.into(),
            original: original.map(<[u8]>::to_vec),
            written_sha256: sha256(written),
        }
    }

    #[test]
    fn an_untouched_list_goes_back_to_its_original_bytes_or_disappears() {
        let existed = prior(Some(b"-x.desktop\n# c\n"), b"ID\n-x.desktop\n# c\n");
        assert_eq!(
            list_restore(b"ID\n-x.desktop\n# c\n", &existed),
            ListRestore::Write(b"-x.desktop\n# c\n".to_vec())
        );
        let empty = prior(Some(b""), b"ID\n");
        assert_eq!(
            list_restore(b"ID\n", &empty),
            ListRestore::Write(Vec::new())
        );
        let absent = prior(None, b"ID\n");
        assert_eq!(list_restore(b"ID\n", &absent), ListRestore::Delete);
    }

    #[test]
    fn an_edited_list_only_loses_our_entry() {
        let existed = prior(Some(b"a\n"), b"ID\na\n");
        for current in [&b"ID\na\nb\n"[..], b"a\n", b"", b"ID\na", b"ID\r\na\r\n"] {
            assert_eq!(list_restore(current, &existed), ListRestore::RemoveEntry);
        }
        let absent = prior(None, b"ID\n");
        assert_eq!(list_restore(b"ID\nb\n", &absent), ListRestore::RemoveEntry);
        assert_eq!(list_restore(b"", &absent), ListRestore::RemoveEntry);
    }
}
