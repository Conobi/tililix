//! The environment a pane's child process starts with.
//!
//! Built in full before `fork` and handed to `execve`, so nothing is
//! `setenv`'d or allocated in the child. Pure: the caller passes the inherited
//! environment (normally `std::env::vars_os()`).

use std::ffi::{OsStr, OsString};

/// Other terminals' and multiplexers' identity variables. Inherited, they make
/// those tools (`kitten @`, `wezterm cli`, `tmux`, VTE's prompt hook) act on
/// the terminal that started Tililix or misdetect features; an inherited
/// `TMUX` even makes `tmux` refuse to start.
const FOREIGN_VARS: &[&str] = &[
    "VTE_VERSION",
    "TILIX_ID",
    "KITTY_WINDOW_ID",
    "KITTY_PID",
    "KITTY_LISTEN_ON",
    "KITTY_PUBLIC_KEY",
    "WEZTERM_PANE",
    "WEZTERM_UNIX_SOCKET",
    "WEZTERM_EXECUTABLE",
    "WEZTERM_EXECUTABLE_DIR",
    "KONSOLE_DBUS_SERVICE",
    "KONSOLE_DBUS_SESSION",
    "KONSOLE_DBUS_WINDOW",
    "KONSOLE_VERSION",
    "SHELL_SESSION_ID",
    "GNOME_TERMINAL_SCREEN",
    "GNOME_TERMINAL_SERVICE",
    "TERMINATOR_UUID",
    "TERMINATOR_DBUS_NAME",
    "TERMINATOR_DBUS_PATH",
    "WT_SESSION",
    "WT_PROFILE_ID",
    "ITERM_SESSION_ID",
    "LC_TERMINAL",
    "LC_TERMINAL_VERSION",
    "WINDOWID",
    "COLORFGBG",
    "TMUX",
    "TMUX_PANE",
    "STY",
    "ZELLIJ",
    "ZELLIJ_SESSION_NAME",
    "ZELLIJ_PANE_ID",
    "DESKTOP_STARTUP_ID",
    "XDG_ACTIVATION_TOKEN",
];

/// Namespaces owned by one other terminal; every variable under them is dropped.
const FOREIGN_PREFIXES: &[&str] = &["ALACRITTY_", "GHOSTTY_"];

/// Names the pane a `tililix` verb runs in; the default `--pane` target.
pub const PANE_VAR: &str = "TILILIX_PANE";

/// Builds a child's environment: `inherited` minus other terminals' identity
/// variables and any inherited `TILILIX_PANE`, plus `TERM=xterm-256color`,
/// `COLORTERM=truecolor`, `TERM_PROGRAM=tililix`, `TERM_PROGRAM_VERSION` and,
/// when `pane` is `Some`, `TILILIX_PANE`. Our values always replace inherited ones.
///
/// `TERM` is `xterm-256color` because Tililix ships no terminfo entry and
/// libghostty-vt speaks xterm; a missing entry would break ncurses.
pub fn child_env(
    inherited: impl IntoIterator<Item = (OsString, OsString)>,
    pane: Option<u32>,
) -> Vec<(OsString, OsString)> {
    let ours = [
        ("TERM", "xterm-256color"),
        ("COLORTERM", "truecolor"),
        ("TERM_PROGRAM", "tililix"),
        ("TERM_PROGRAM_VERSION", env!("CARGO_PKG_VERSION")),
    ];
    let mut env: Vec<(OsString, OsString)> = inherited
        .into_iter()
        .filter(|(key, _)| !is_replaced(key, &ours))
        .collect();
    env.extend(ours.map(|(k, v)| (OsString::from(k), OsString::from(v))));
    if let Some(n) = pane {
        env.push((PANE_VAR.into(), n.to_string().into()));
    }
    env
}

/// Whether an inherited `key` is dropped: a foreign identity variable, one of
/// ours (re-added with our value), or `TILILIX_PANE` (only the pane's own may exist).
fn is_replaced(key: &OsStr, ours: &[(&str, &str)]) -> bool {
    let Some(key) = key.to_str() else {
        return false;
    };
    key == PANE_VAR
        || ours.iter().any(|(k, _)| *k == key)
        || FOREIGN_VARS.contains(&key)
        || FOREIGN_PREFIXES.iter().any(|p| key.starts_with(p))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::ffi::OsString;

    fn pairs(list: &[(&str, &str)]) -> Vec<(OsString, OsString)> {
        list.iter()
            .map(|(k, v)| (OsString::from(k), OsString::from(v)))
            .collect()
    }

    fn env_of(list: &[(&str, &str)], pane: Option<u32>) -> HashMap<String, String> {
        child_env(pairs(list), pane)
            .into_iter()
            .map(|(k, v)| {
                (
                    k.into_string().expect("utf-8 key"),
                    v.into_string().expect("utf-8 value"),
                )
            })
            .collect()
    }

    #[test]
    fn sets_the_five_variables() {
        let env = env_of(&[], Some(7));
        assert_eq!(env["TERM"], "xterm-256color");
        assert_eq!(env["COLORTERM"], "truecolor");
        assert_eq!(env["TERM_PROGRAM"], "tililix");
        assert_eq!(env["TERM_PROGRAM_VERSION"], env!("CARGO_PKG_VERSION"));
        assert_eq!(env["TILILIX_PANE"], "7");
    }

    #[test]
    fn overwrites_inherited_term_and_never_inherits_a_pane() {
        let inherited = [("TERM", "xterm-kitty"), ("TILILIX_PANE", "3")];
        let raw = child_env(pairs(&inherited), None);
        assert_eq!(
            raw.iter().filter(|(k, _)| k == "TERM").count(),
            1,
            "one TERM, not two"
        );
        let env = env_of(&inherited, None);
        assert_eq!(env["TERM"], "xterm-256color");
        assert!(
            !env.contains_key("TILILIX_PANE"),
            "a pane never inherits another pane's id"
        );
    }

    #[test]
    fn strips_every_foreign_name_and_prefix() {
        let mut inherited: Vec<(&str, &str)> = FOREIGN_VARS.iter().map(|k| (*k, "x")).collect();
        inherited.push(("ALACRITTY_SOCKET", "x"));
        inherited.push(("GHOSTTY_RESOURCES_DIR", "x"));
        let env = env_of(&inherited, None);
        let ours = ["TERM", "COLORTERM", "TERM_PROGRAM", "TERM_PROGRAM_VERSION"];
        let leaked: Vec<&String> = env.keys().filter(|k| !ours.contains(&k.as_str())).collect();
        assert!(leaked.is_empty(), "leaked: {leaked:?}");
    }

    #[test]
    fn keeps_unrelated_variables() {
        let env = env_of(
            &[("PATH", "/usr/bin"), ("KITTY_CONFIG_DIRECTORY", "/k")],
            None,
        );
        assert_eq!(env["PATH"], "/usr/bin");
        assert_eq!(env["KITTY_CONFIG_DIRECTORY"], "/k");
    }

    #[test]
    fn programs_cannot_mistake_tililix_for_another_terminal() {
        // Programs pick their notification and progress protocols from these.
        let inherited = [
            ("TERM_PROGRAM", "ghostty"),
            ("TERM_PROGRAM_VERSION", "1.2.0"),
            ("VTE_VERSION", "7600"),
            ("KITTY_WINDOW_ID", "1"),
            ("KITTY_PID", "2"),
            ("KITTY_PUBLIC_KEY", "k"),
            ("WT_SESSION", "s"),
            ("WT_PROFILE_ID", "p"),
            ("ITERM_SESSION_ID", "i"),
            ("GHOSTTY_RESOURCES_DIR", "/g"),
            ("KONSOLE_VERSION", "240"),
            ("WEZTERM_PANE", "3"),
            ("WEZTERM_EXECUTABLE", "/w"),
        ];
        let env = env_of(&inherited, None);
        assert_eq!(env["TERM_PROGRAM"], "tililix");
        assert_eq!(env["TERM_PROGRAM_VERSION"], env!("CARGO_PKG_VERSION"));
        for (key, _) in &inherited[2..] {
            assert!(!env.contains_key(*key), "{key} leaked");
        }
    }
}
