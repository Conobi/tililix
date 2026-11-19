//! Whether Tililix's terminfo entry is installed, looked up the way ncurses
//! does, and the `TERM` a pane gets because of it. std only: the pure choice
//! is in `tililix_core::term_type`.

use std::ffi::{OsStr, OsString};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use tililix_core::term_type::{resolve, TermChoice, TERM_FALLBACK, TERM_TILILIX};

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
/// first-letter layout (`x/xterm-tililix`) or the hexadecimal one some ncurses
/// builds use (`78/xterm-tililix`). A name with a separator never matches.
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

/// The `TERM` for a pane spawned now. Only `auto` probes the filesystem (so an
/// install while Tililix runs takes effect at the next spawn); it falls back
/// to `xterm-256color` and logs one warning per process when the entry is missing.
pub fn choose_term(choice: TermChoice) -> &'static str {
    let term = resolve(choice, || {
        entry_installed(TERM_TILILIX, &SearchEnv::from_process())
    });
    if choice == TermChoice::Auto && term == TERM_FALLBACK && first_time(&WARNED) {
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
        a.put("x/xterm-tililix");
        let b = Scratch::new("hex");
        b.put("78/xterm-tililix");
        for dir in [&a, &b] {
            let dirs = [dir.0.clone()];
            assert!(has_entry(&dirs, "xterm-tililix"), "{:?}", dir.0);
        }
    }

    #[test]
    fn a_missing_file_a_directory_and_a_wrong_name_are_not_an_entry() {
        let s = Scratch::new("miss");
        let dirs = [s.0.clone()];
        assert!(!has_entry(&dirs, "xterm-tililix"));
        std::fs::create_dir_all(s.0.join("x/xterm-tililix")).expect("a directory of that name");
        assert!(
            !has_entry(&dirs, "xterm-tililix"),
            "a directory is not an entry"
        );
        s.put("x/xterm-other");
        assert!(!has_entry(&dirs, "xterm-tililix"));
        assert!(!has_entry(&dirs, ""), "an empty name matches nothing");
    }

    #[test]
    fn the_entry_is_found_through_each_variable() {
        let s = Scratch::new("vars");
        s.put("x/xterm-tililix");
        let root = s.0.to_str().expect("utf-8 temp dir");
        assert!(entry_installed(
            "xterm-tililix",
            &env(Some(root), None, None)
        ));
        assert!(entry_installed(
            "xterm-tililix",
            &env(None, None, Some(&format!("/nonexistent:{root}")))
        ));
        let home = Scratch::new("home");
        home.put(".terminfo/x/xterm-tililix");
        assert!(entry_installed(
            "xterm-tililix",
            &env(None, home.0.to_str(), None)
        ));
        assert!(
            !entry_installed(
                "xterm-tililix",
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
        has_entry(&SYSTEM_DIRS.map(PathBuf::from), "xterm-tililix")
    }

    #[test]
    fn a_hostile_name_cannot_leave_the_directory() {
        let s = Scratch::new("hostile");
        s.put("x/xterm-tililix");
        let dirs = [s.0.join("sub")];
        assert!(!has_entry(&dirs, "../x/xterm-tililix"));
        assert!(!has_entry(&dirs, "x/../x/xterm-tililix"));
    }

    #[test]
    fn the_warning_fires_once() {
        let flag = AtomicBool::new(false);
        assert!(first_time(&flag));
        assert!(!first_time(&flag));
        assert!(!first_time(&flag));
    }

    #[test]
    fn an_explicit_choice_is_returned_without_a_lookup() {
        assert_eq!(choose_term(TermChoice::XtermTililix), "xterm-tililix");
        assert_eq!(choose_term(TermChoice::Xterm256Color), "xterm-256color");
    }
}
