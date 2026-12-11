//! Whether Tililix's terminfo entry is installed, looked up the way ncurses
//! does, and the `TERM` a pane gets because of it. std only; shared by the
//! app and by the host agent.

use std::ffi::{OsStr, OsString};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

/// Name of Tililix's own terminfo entry. Both halves are matched by name in
/// the wild: Debian's and Ubuntu's stock `.bashrc` colour the prompt only for
/// `*-256color`, and set the window title (as tmux enables its title, focus and
/// clipboard features) only for `xterm*`.
pub const TERM_TILILIX: &str = "xterm-tililix-256color";

/// The entry every ncurses carries; a child gets it when ours is absent.
pub const TERM_FALLBACK: &str = "xterm-256color";

/// [`TERM_TILILIX`] when its entry is installed, else [`TERM_FALLBACK`].
pub fn term_for(entry_installed: bool) -> &'static str {
    if entry_installed {
        TERM_TILILIX
    } else {
        TERM_FALLBACK
    }
}

/// Where ncurses looks when no variable says otherwise.
const SYSTEM_DIRS: [&str; 4] = [
    "/etc/terminfo",
    "/lib/terminfo",
    "/usr/share/terminfo",
    "/usr/lib/terminfo",
];

/// Set by the first warning, so a missing entry is reported once per process.
static WARNED: AtomicBool = AtomicBool::new(false);

/// The environment variables the search reads, taken once so tests need no `set_var`.
#[derive(Debug, Default, Clone)]
pub struct SearchEnv {
    /// `$TERMINFO`: one directory.
    pub terminfo: Option<OsString>,
    /// `$HOME`, whose `.terminfo` is searched next.
    pub home: Option<OsString>,
    /// `$TERMINFO_DIRS`: `:`-separated, an empty item standing for the system directories.
    pub terminfo_dirs: Option<OsString>,
}

impl SearchEnv {
    /// The current process's variables.
    pub fn from_process() -> Self {
        Self {
            terminfo: std::env::var_os("TERMINFO"),
            home: std::env::var_os("HOME"),
            terminfo_dirs: std::env::var_os("TERMINFO_DIRS"),
        }
    }

    /// The three variables out of an environment given as pairs (the agent's
    /// base environment), ignoring every other entry.
    pub fn from_pairs(pairs: &[(OsString, OsString)]) -> Self {
        let get = |name: &str| {
            pairs
                .iter()
                .find(|(key, _)| key == OsStr::new(name))
                .map(|(_, value)| value.clone())
        };
        Self {
            terminfo: get("TERMINFO"),
            home: get("HOME"),
            terminfo_dirs: get("TERMINFO_DIRS"),
        }
    }
}

fn non_empty(v: &Option<OsString>) -> Option<&OsStr> {
    v.as_deref().filter(|s| !s.is_empty())
}

/// The directories to search, in ncurses order: `$TERMINFO`, `~/.terminfo`,
/// `$TERMINFO_DIRS`, then the system directories. Duplicates are harmless.
pub fn search_dirs(env: &SearchEnv) -> Vec<PathBuf> {
    let system = || SYSTEM_DIRS.into_iter().map(PathBuf::from);
    let mut dirs = Vec::new();
    if let Some(dir) = non_empty(&env.terminfo) {
        dirs.push(PathBuf::from(dir));
    }
    if let Some(home) = non_empty(&env.home) {
        dirs.push(Path::new(home).join(".terminfo"));
    }
    if let Some(list) = non_empty(&env.terminfo_dirs) {
        for item in list.as_bytes().split(|&b| b == b':') {
            if item.is_empty() {
                dirs.extend(system());
            } else {
                dirs.push(PathBuf::from(OsStr::from_bytes(item)));
            }
        }
    }
    dirs.extend(system());
    dirs
}

/// Whether a regular file for `name` exists under any of `dirs`, in the
/// first-letter layout (`x/xterm-tililix-256color`) or the hexadecimal one some ncurses
/// builds use (`78/xterm-tililix-256color`). A name with a separator never matches.
fn has_entry(dirs: &[PathBuf], name: &str) -> bool {
    let Some(first) = name.chars().next() else {
        return false;
    };
    if name.contains('/') || name.contains('\0') {
        return false;
    }
    let letter = first.to_string();
    let hex = format!("{:02x}", u32::from(first));
    dirs.iter().any(|dir| {
        [&letter, &hex]
            .iter()
            .any(|sub| dir.join(sub).join(name).is_file())
    })
}

/// Whether the terminfo entry `name` resolves with `env`.
pub fn entry_installed(name: &str, env: &SearchEnv) -> bool {
    has_entry(&search_dirs(env), name)
}

/// True the first time it is called with `flag`.
fn first_time(flag: &AtomicBool) -> bool {
    !flag.swap(true, Ordering::Relaxed)
}

/// The `TERM` for a pane spawned now. Probes the filesystem on every call, so
/// an install while Tililix runs takes effect at the next spawn; logs one
/// warning per process when the entry is missing.
pub fn choose_term() -> &'static str {
    choose_term_in(&SearchEnv::from_process())
}

/// [`choose_term`] for the variables of `env`: the host agent searches with the
/// environment its children will get, not its own.
pub fn choose_term_in(env: &SearchEnv) -> &'static str {
    let term = term_for(entry_installed(TERM_TILILIX, env));
    if term == TERM_FALLBACK && first_time(&WARNED) {
        log::warn!("terminfo entry {TERM_TILILIX} not found; panes get TERM={TERM_FALLBACK}");
    }
    term
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsString;
    use std::path::PathBuf;

    /// A scratch directory under the temp dir, removed on drop.
    struct Scratch(PathBuf);

    impl Scratch {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir()
                .join(format!("tililix-terminfo-{}-{name}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).expect("scratch dir");
            Self(dir)
        }

        fn put(&self, rel: &str) {
            let path = self.0.join(rel);
            std::fs::create_dir_all(path.parent().expect("parent")).expect("dirs");
            std::fs::write(path, b"x").expect("file");
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn env(terminfo: Option<&str>, home: Option<&str>, dirs: Option<&str>) -> SearchEnv {
        let os = |s: &str| OsString::from(s);
        SearchEnv {
            terminfo: terminfo.map(os),
            home: home.map(os),
            terminfo_dirs: dirs.map(os),
        }
    }

    #[test]
    fn search_order_is_terminfo_home_terminfo_dirs_then_system() {
        let dirs = search_dirs(&env(Some("/t"), Some("/h"), Some("/a:/b")));
        let want: Vec<PathBuf> = ["/t", "/h/.terminfo", "/a", "/b"]
            .into_iter()
            .chain(SYSTEM_DIRS)
            .map(PathBuf::from)
            .collect();
        assert_eq!(dirs, want);
    }

    #[test]
    fn empty_variables_are_ignored_and_an_empty_dirs_item_means_the_defaults() {
        assert_eq!(
            search_dirs(&env(Some(""), Some(""), Some(""))),
            SYSTEM_DIRS.map(PathBuf::from)
        );
        let dirs = search_dirs(&env(None, None, Some("/a::/b")));
        let want: Vec<PathBuf> = ["/a"]
            .into_iter()
            .chain(SYSTEM_DIRS)
            .chain(["/b"])
            .chain(SYSTEM_DIRS)
            .map(PathBuf::from)
            .collect();
        assert_eq!(dirs, want);
    }

    #[test]
    fn the_first_letter_layout_and_the_hashed_layout_are_both_found() {
        let a = Scratch::new("letter");
        a.put("x/xterm-tililix-256color");
        let b = Scratch::new("hex");
        b.put("78/xterm-tililix-256color");
        for dir in [&a, &b] {
            let dirs = [dir.0.clone()];
            assert!(has_entry(&dirs, "xterm-tililix-256color"), "{:?}", dir.0);
        }
    }

    #[test]
    fn a_missing_file_a_directory_and_a_wrong_name_are_not_an_entry() {
        let s = Scratch::new("miss");
        let dirs = [s.0.clone()];
        assert!(!has_entry(&dirs, "xterm-tililix-256color"));
        std::fs::create_dir_all(s.0.join("x/xterm-tililix-256color"))
            .expect("a directory of that name");
        assert!(
            !has_entry(&dirs, "xterm-tililix-256color"),
            "a directory is not an entry"
        );
        s.put("x/xterm-other");
        assert!(!has_entry(&dirs, "xterm-tililix-256color"));
        assert!(!has_entry(&dirs, ""), "an empty name matches nothing");
    }

    #[test]
    fn the_entry_is_found_through_each_variable() {
        let s = Scratch::new("vars");
        s.put("x/xterm-tililix-256color");
        let root = s.0.to_str().expect("utf-8 temp dir");
        assert!(entry_installed(
            "xterm-tililix-256color",
            &env(Some(root), None, None)
        ));
        assert!(entry_installed(
            "xterm-tililix-256color",
            &env(None, None, Some(&format!("/nonexistent:{root}")))
        ));
        let home = Scratch::new("home");
        home.put(".terminfo/x/xterm-tililix-256color");
        assert!(entry_installed(
            "xterm-tililix-256color",
            &env(None, home.0.to_str(), None)
        ));
        assert!(
            !entry_installed(
                "xterm-tililix-256color",
                &env(
                    Some("/nonexistent"),
                    Some("/nonexistent"),
                    Some("/nonexistent")
                )
            ) || system_has_it()
        );
    }

    /// The machine running the tests may have the entry installed system-wide.
    fn system_has_it() -> bool {
        has_entry(&SYSTEM_DIRS.map(PathBuf::from), "xterm-tililix-256color")
    }

    #[test]
    fn a_hostile_name_cannot_leave_the_directory() {
        let s = Scratch::new("hostile");
        s.put("x/xterm-tililix-256color");
        let dirs = [s.0.join("sub")];
        assert!(!has_entry(&dirs, "../x/xterm-tililix-256color"));
        assert!(!has_entry(&dirs, "x/../x/xterm-tililix-256color"));
    }

    #[test]
    fn the_warning_fires_once() {
        let flag = AtomicBool::new(false);
        assert!(first_time(&flag));
        assert!(!first_time(&flag));
        assert!(!first_time(&flag));
    }

    #[test]
    fn the_entry_is_used_only_when_installed() {
        assert_eq!(term_for(true), "xterm-tililix-256color");
        assert_eq!(term_for(false), "xterm-256color");
    }

    #[test]
    fn a_search_env_built_from_pairs_reads_only_the_three_variables() {
        let pairs = vec![
            (OsString::from("HOME"), OsString::from("/h")),
            (OsString::from("TERMINFO"), OsString::from("/t")),
            (OsString::from("TERMINFO_DIRS"), OsString::from("/a:/b")),
            (OsString::from("PATH"), OsString::from("/bin")),
        ];
        let env = SearchEnv::from_pairs(&pairs);
        assert_eq!(env.home.as_deref(), Some(OsStr::new("/h")));
        assert_eq!(env.terminfo.as_deref(), Some(OsStr::new("/t")));
        assert_eq!(env.terminfo_dirs.as_deref(), Some(OsStr::new("/a:/b")));
    }

    #[test]
    fn choose_term_in_follows_the_given_env_not_the_process() {
        let s = Scratch::new("choose");
        s.put("x/xterm-tililix-256color");
        let root = s.0.to_str().expect("utf-8 temp dir");
        assert_eq!(
            choose_term_in(&env(Some(root), None, None)),
            "xterm-tililix-256color"
        );
    }
}
