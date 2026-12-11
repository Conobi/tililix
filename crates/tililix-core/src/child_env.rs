//! The environment a pane's child process starts with, and the `GDK_DEBUG`
//! value Tililix itself runs with.
//!
//! Built in full before `fork` and handed to `execve`, so nothing is
//! `setenv`'d or allocated in the child. Pure: the caller passes the inherited
//! environment (normally `std::env::vars_os()`).

use std::ffi::{OsStr, OsString};
use std::os::unix::ffi::{OsStrExt, OsStringExt};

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

/// What Tililix supports, in iTerm2's "Terminal Feature Reporting" encoding
/// (`TERM_FEATURES`): `T3` 24-bit colour in both SGR forms, `Cw` OSC 52 writes,
/// `Lr` DECSLRM, `M` mouse reporting (1000/1002/1003/1006), `Sc3` DECSCUSR 1–6
/// (mode 0 resets to libghostty's block, not the profile's cursor), `U` basic
/// Unicode, `Ts2` title setting (no title stack), `B` bracketed paste, `F`
/// focus reporting, `Gs` strikethrough, `Sy` synchronized output, `H` OSC 8,
/// `No` OSC 9 notifications, `P` OSC 9;4 progress (cargo's progress bar keys
/// on it). Left out: overline, sixel and the OSC 1337 file protocol are not
/// implemented; ambiguous-wide cells are narrow.
const TERM_FEATURES: &str = "T3CwLrMSc3UTs2BFGsSyHNoP";
/// [`TERM_FEATURES`] without `Cw`, for `[clipboard] write = deny`.
const TERM_FEATURES_NO_CLIPBOARD: &str = "T3LrMSc3UTs2BFGsSyHNoP";

/// Names the pane a `tililix` verb runs in; the default `--pane` target.
pub const PANE_VAR: &str = "TILILIX_PANE";

/// GDK's debug variable: Tililix runs with `gl-prefer-gl` added, its children with the user's value.
pub const GDK_DEBUG_VAR: &str = "GDK_DEBUG";

/// Makes GDK pick desktop GL over GLES for every context, the display's included.
pub const PREFER_GL_FLAG: &str = "gl-prefer-gl";

/// Separators `gdk_parse_debug_var` splits on; empty tokens are reported as unrecognised.
const GDK_SEPARATORS: &[u8] = b":;, \t";

/// The user's value plus `gl-prefer-gl`, tokenised like GDK (separators `:` `;` `,` space,
/// tab; ASCII case-insensitive). Byte-for-byte unchanged when the flag or an `all` token is
/// present: GDK's `all` means every flag minus the listed ones, so appending would switch the
/// preference off. Non-UTF-8 bytes are kept; no empty token is ever added.
pub fn with_prefer_gl(original: Option<&OsStr>) -> OsString {
    let bytes = original.map(OsStrExt::as_bytes).unwrap_or_default();
    let listed = |name: &str| {
        bytes
            .split(|b| GDK_SEPARATORS.contains(b))
            .any(|token| token.eq_ignore_ascii_case(name.as_bytes()))
    };
    if listed("all") || listed(PREFER_GL_FLAG) {
        return OsStr::from_bytes(bytes).to_owned();
    }
    let mut out = bytes.to_vec();
    if out.last().is_some_and(|b| !GDK_SEPARATORS.contains(b)) {
        out.push(b',');
    }
    out.extend_from_slice(PREFER_GL_FLAG.as_bytes());
    OsString::from_vec(out)
}

/// One variable whose inherited value a child must not see: put back to `original`, or
/// removed when it is `None`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Restore<'a> {
    pub key: &'a str,
    pub original: Option<&'a OsStr>,
}

/// Builds a child's environment: `inherited` minus other terminals' identity
/// variables and any inherited `TILILIX_PANE`, then each `restore` applied
/// (it overrides `inherited`, never our own variables), plus
/// `TERM` (the caller's `term`), `COLORTERM=truecolor`, `TERM_PROGRAM=tililix`,
/// `TERM_PROGRAM_VERSION`, `TERM_FEATURES` and, when `pane` is `Some`,
/// `TILILIX_PANE`. Our values always replace inherited ones.
///
/// `TERM` is chosen per spawn by the caller (whether the
/// `xterm-tililix-256color` entry is installed); `TERMINFO` and
/// `TERMINFO_DIRS` are never set or removed.
/// `TERM_FEATURES` advertises OSC 52 writes only when `clipboard_write`
/// (the `[clipboard] write` policy at spawn; the child keeps that answer).
pub fn child_env(
    inherited: impl IntoIterator<Item = (OsString, OsString)>,
    term: &str,
    pane: Option<u32>,
    restore: &[Restore<'_>],
    clipboard_write: bool,
) -> Vec<(OsString, OsString)> {
    let [colorterm, program, version, features] = identity_vars(clipboard_write);
    let ours = [("TERM", term), colorterm, program, version, features];
    let restore: Vec<&Restore<'_>> = restore
        .iter()
        .filter(|r| r.key != PANE_VAR && !ours.iter().any(|(k, _)| *k == r.key))
        .collect();
    let mut env: Vec<(OsString, OsString)> = inherited
        .into_iter()
        .filter(|(key, _)| !is_replaced(key, &ours))
        .filter(|(key, _)| !restore.iter().any(|r| key.as_os_str() == OsStr::new(r.key)))
        .collect();
    env.extend(
        restore
            .iter()
            .filter_map(|r| r.original.map(|v| (OsString::from(r.key), v.to_owned()))),
    );
    env.extend(ours.map(|(k, v)| (OsString::from(k), OsString::from(v))));
    if let Some(n) = pane {
        env.push((PANE_VAR.into(), n.to_string().into()));
    }
    env
}

/// The identity variables every Tililix child gets, `TERM` aside: the
/// `clipboard_write` flag picks the `TERM_FEATURES` that is truthful.
fn identity_vars(clipboard_write: bool) -> [(&'static str, &'static str); 4] {
    [
        ("COLORTERM", "truecolor"),
        ("TERM_PROGRAM", "tililix"),
        ("TERM_PROGRAM_VERSION", crate::version::VERSION),
        (
            "TERM_FEATURES",
            if clipboard_write {
                TERM_FEATURES
            } else {
                TERM_FEATURES_NO_CLIPBOARD
            },
        ),
    ]
}

/// The Tililix-owned part of a child's environment, for a child that starts on
/// the host agent: which variables to set, and which of the host's to remove.
/// `TERM` is the agent's choice (`auto_term`) and `TERMINFO*` is never touched.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentOverlay {
    pub set: Vec<(OsString, OsString)>,
    pub unset: Vec<OsString>,
    pub unset_prefixes: Vec<OsString>,
}

/// The overlay equivalent to [`child_env`] with no restores: same variables,
/// same removals, applied by the agent to the host's session environment.
pub fn agent_overlay(pane: Option<u32>, clipboard_write: bool) -> AgentOverlay {
    let mut set: Vec<(OsString, OsString)> = identity_vars(clipboard_write)
        .into_iter()
        .map(|(k, v)| (OsString::from(k), OsString::from(v)))
        .collect();
    if let Some(n) = pane {
        set.push((PANE_VAR.into(), n.to_string().into()));
    }
    let mut unset: Vec<OsString> = FOREIGN_VARS.iter().map(OsString::from).collect();
    unset.push(PANE_VAR.into());
    AgentOverlay {
        set,
        unset,
        unset_prefixes: FOREIGN_PREFIXES.iter().map(OsString::from).collect(),
    }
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
        env_with_term(list, pane, "xterm-256color")
    }

    fn env_with_term(
        list: &[(&str, &str)],
        pane: Option<u32>,
        term: &str,
    ) -> HashMap<String, String> {
        child_env(pairs(list), term, pane, &[], true)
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
        assert_eq!(env["TERM_PROGRAM_VERSION"], crate::version::VERSION);
        assert_eq!(env["TILILIX_PANE"], "7");
    }

    #[test]
    fn term_is_the_callers_string_and_replaces_an_inherited_one() {
        let env = env_with_term(&[("TERM", "xterm-kitty")], None, "xterm-tililix-256color");
        assert_eq!(env["TERM"], "xterm-tililix-256color");
        let raw = child_env(
            pairs(&[("TERM", "linux")]),
            "xterm-tililix-256color",
            None,
            &[],
            true,
        );
        assert_eq!(
            raw.iter().filter(|(k, _)| k == "TERM").count(),
            1,
            "one TERM, not two"
        );
        assert!(!env.contains_key("TERMINFO"), "TERMINFO is never set");
        assert!(
            !env.contains_key("TERMINFO_DIRS"),
            "TERMINFO_DIRS is never set"
        );
    }

    #[test]
    fn terminfo_variables_the_user_has_are_left_alone() {
        let env = env_of(
            &[("TERMINFO", "/opt/user/terminfo"), ("TERMINFO_DIRS", "/x")],
            None,
        );
        assert_eq!(env["TERMINFO"], "/opt/user/terminfo");
        assert_eq!(env["TERMINFO_DIRS"], "/x");
    }

    #[test]
    fn overwrites_inherited_term_and_never_inherits_a_pane() {
        let inherited = [("TERM", "xterm-kitty"), ("TILILIX_PANE", "3")];
        let raw = child_env(pairs(&inherited), "xterm-256color", None, &[], true);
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
        let ours = [
            "TERM",
            "COLORTERM",
            "TERM_PROGRAM",
            "TERM_PROGRAM_VERSION",
            "TERM_FEATURES",
        ];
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
        assert_eq!(env["TERM_PROGRAM_VERSION"], crate::version::VERSION);
        for (key, _) in &inherited[2..] {
            assert!(!env.contains_key(*key), "{key} leaked");
        }
    }

    /// `TERM_FEATURES` as the child sees it, split into codes (an uppercase
    /// letter, then lowercase letters and digits).
    fn feature_codes(clipboard_write: bool) -> Vec<String> {
        let inherited = [("TERM_FEATURES", "T3LrMSc7UB")];
        let raw = child_env(
            pairs(&inherited),
            "xterm-256color",
            None,
            &[],
            clipboard_write,
        );
        let values = values_of(&raw, "TERM_FEATURES");
        assert_eq!(values.len(), 1, "the inherited value is replaced, not kept");
        let mut codes: Vec<String> = Vec::new();
        for ch in String::from_utf8(values[0].clone()).expect("ASCII").chars() {
            assert!(ch.is_ascii_alphanumeric(), "{ch:?} would end the list");
            match codes.last_mut() {
                Some(code) if !ch.is_ascii_uppercase() => code.push(ch),
                _ => codes.push(ch.to_string()),
            }
        }
        codes
    }

    #[test]
    fn term_features_advertise_progress_and_focus_reporting() {
        for clipboard_write in [true, false] {
            let codes = feature_codes(clipboard_write);
            for code in ["P", "F", "T3", "M"] {
                assert!(codes.iter().any(|c| c == code), "{code} in {codes:?}");
            }
        }
    }

    #[test]
    fn term_features_advertise_clipboard_writes_only_when_allowed() {
        let allowed = feature_codes(true);
        let denied = feature_codes(false);
        assert!(allowed.iter().any(|c| c == "Cw"), "{allowed:?}");
        assert!(!denied.iter().any(|c| c == "Cw"), "{denied:?}");
        let without_cw: Vec<&String> = allowed.iter().filter(|c| *c != "Cw").collect();
        assert_eq!(
            without_cw,
            denied.iter().collect::<Vec<_>>(),
            "only Cw differs"
        );
    }

    use std::os::unix::ffi::{OsStrExt, OsStringExt};

    /// `with_prefer_gl` on a UTF-8 value, as a `String`.
    fn prefer(value: Option<&str>) -> String {
        with_prefer_gl(value.map(OsStr::new))
            .into_string()
            .expect("utf-8 in, utf-8 out")
    }

    #[test]
    fn with_prefer_gl_sets_the_flag_when_unset_or_empty() {
        assert_eq!(prefer(None), "gl-prefer-gl");
        assert_eq!(prefer(Some("")), "gl-prefer-gl");
    }

    #[test]
    fn with_prefer_gl_appends_to_a_value() {
        assert_eq!(prefer(Some("gl-debug")), "gl-debug,gl-prefer-gl");
    }

    #[test]
    fn with_prefer_gl_appends_after_mixed_separators() {
        for value in [
            "gl-debug:misc",
            "gl-debug misc",
            "gl-debug;misc",
            "gl-debug\tmisc",
        ] {
            assert_eq!(prefer(Some(value)), format!("{value},gl-prefer-gl"));
        }
    }

    #[test]
    fn with_prefer_gl_keeps_the_flag_in_any_case() {
        for value in [
            "GL-Prefer-GL",
            "misc,gl-prefer-gl",
            "misc gl-prefer-gl:frames",
        ] {
            assert_eq!(prefer(Some(value)), value);
        }
    }

    #[test]
    fn with_prefer_gl_keeps_all() {
        // GDK's `all` is every flag minus the listed ones: the preference is already on.
        for value in ["all", "ALL", "misc:all"] {
            assert_eq!(prefer(Some(value)), value);
        }
    }

    #[test]
    fn with_prefer_gl_keeps_all_with_the_flag() {
        // "Everything except gl-prefer-gl": the user turned the preference off.
        assert_eq!(prefer(Some("all,gl-prefer-gl")), "all,gl-prefer-gl");
    }

    #[test]
    fn with_prefer_gl_appends_to_help() {
        assert_eq!(prefer(Some("help")), "help,gl-prefer-gl");
    }

    #[test]
    fn with_prefer_gl_keeps_non_utf8_bytes() {
        let original = OsStr::from_bytes(b"gl-debug\xff");
        let out = with_prefer_gl(Some(original));
        assert_eq!(out.into_vec(), b"gl-debug\xff,gl-prefer-gl".to_vec());
    }

    #[test]
    fn with_prefer_gl_does_not_double_a_trailing_separator() {
        // An empty token makes GDK print `Unrecognized value ""`.
        assert_eq!(prefer(Some("gl-debug,")), "gl-debug,gl-prefer-gl");
        assert_eq!(prefer(Some("gl-debug ")), "gl-debug gl-prefer-gl");
    }

    #[test]
    fn with_prefer_gl_matches_whole_tokens_only() {
        assert_eq!(prefer(Some("gl-prefer-glx")), "gl-prefer-glx,gl-prefer-gl");
        assert_eq!(prefer(Some("xgl-prefer-gl")), "xgl-prefer-gl,gl-prefer-gl");
        assert_eq!(prefer(Some("small")), "small,gl-prefer-gl");
    }

    /// Every value `env` holds for `key`, in order, as raw bytes.
    fn values_of(env: &[(OsString, OsString)], key: &str) -> Vec<Vec<u8>> {
        env.iter()
            .filter(|(k, _)| k == key)
            .map(|(_, v)| v.clone().into_vec())
            .collect()
    }

    #[test]
    fn child_env_restores_the_original() {
        let inherited = pairs(&[("GDK_DEBUG", "gl-debug,gl-prefer-gl"), ("PATH", "/usr/bin")]);
        let original = OsStr::from_bytes(b"gl-debug\xff");
        let restore = [Restore {
            key: GDK_DEBUG_VAR,
            original: Some(original),
        }];
        let env = child_env(inherited, "xterm-256color", None, &restore, true);
        assert_eq!(values_of(&env, "GDK_DEBUG"), vec![b"gl-debug\xff".to_vec()]);
        assert_eq!(values_of(&env, "PATH"), vec![b"/usr/bin".to_vec()]);
    }

    #[test]
    fn child_env_removes_an_absent_original() {
        let inherited = pairs(&[("GDK_DEBUG", "gl-prefer-gl")]);
        let restore = [Restore {
            key: GDK_DEBUG_VAR,
            original: None,
        }];
        let env = child_env(inherited, "xterm-256color", Some(4), &restore, true);
        assert!(values_of(&env, "GDK_DEBUG").is_empty(), "{env:?}");
        assert_eq!(values_of(&env, "TILILIX_PANE"), vec![b"4".to_vec()]);
    }

    #[test]
    fn child_env_restore_never_overrides_ours() {
        let restore = [
            Restore {
                key: "TERM",
                original: Some(OsStr::new("dumb")),
            },
            Restore {
                key: PANE_VAR,
                original: Some(OsStr::new("9")),
            },
        ];
        let env = child_env(
            pairs(&[("TERM", "xterm-kitty")]),
            "xterm-256color",
            Some(7),
            &restore,
            true,
        );
        assert_eq!(values_of(&env, "TERM"), vec![b"xterm-256color".to_vec()]);
        assert_eq!(values_of(&env, "TILILIX_PANE"), vec![b"7".to_vec()]);
    }

    /// What the agent does with an overlay, mirrored here: drop `unset`, the
    /// prefixes and what `set` replaces, then add `set`.
    fn apply(base: &[(OsString, OsString)], overlay: &AgentOverlay) -> Vec<(OsString, OsString)> {
        let mut env: Vec<_> = base
            .iter()
            .filter(|(key, _)| {
                !overlay.unset.contains(key)
                    && !overlay
                        .unset_prefixes
                        .iter()
                        .any(|p| key.as_encoded_bytes().starts_with(p.as_encoded_bytes()))
                    && !overlay.set.iter().any(|(k, _)| k == key)
            })
            .cloned()
            .collect();
        env.extend(overlay.set.iter().cloned());
        env
    }

    fn sample_base() -> Vec<(OsString, OsString)> {
        [
            ("PATH", "/usr/bin"),
            ("HOME", "/home/u"),
            ("TERM", "dumb"),
            ("COLORTERM", "24bit"),
            ("TERM_PROGRAM", "other"),
            ("TERM_PROGRAM_VERSION", "9"),
            ("TERM_FEATURES", "x"),
            ("TILILIX_PANE", "99"),
            ("GHOSTTY_RESOURCES_DIR", "/g"),
            ("ALACRITTY_LOG", "/a"),
            ("KITTY_WINDOW_ID", "3"),
            ("WEZTERM_PANE", "1"),
            ("TERMINFO", "/mine"),
        ]
        .map(|(k, v)| (OsString::from(k), OsString::from(v)))
        .to_vec()
    }

    fn sorted_without_term(mut env: Vec<(OsString, OsString)>) -> Vec<(OsString, OsString)> {
        env.retain(|(k, _)| k != "TERM");
        env.sort();
        env
    }

    /// The agent applies the overlay to the host's environment; the local path
    /// applies `child_env` to the sandbox's. Both must give a child the same
    /// view of what Tililix owns.
    #[test]
    fn the_overlay_and_child_env_agree_on_one_environment() {
        for (pane, clipboard) in [
            (Some(3), true),
            (Some(3), false),
            (None, true),
            (None, false),
        ] {
            let local = child_env(sample_base(), "xterm-256color", pane, &[], clipboard);
            let remote = apply(&sample_base(), &agent_overlay(pane, clipboard));
            assert_eq!(
                sorted_without_term(local),
                sorted_without_term(remote),
                "pane {pane:?} clipboard {clipboard}"
            );
        }
    }

    #[test]
    fn the_overlay_never_names_term_or_terminfo() {
        let overlay = agent_overlay(Some(1), true);
        for name in overlay.set.iter().map(|(k, _)| k).chain(&overlay.unset) {
            assert!(
                name != "TERM" && name != "TERMINFO" && name != "TERMINFO_DIRS",
                "{name:?}"
            );
        }
    }

    #[test]
    fn the_overlay_sets_the_pane_only_when_there_is_one() {
        let with = agent_overlay(Some(7), true);
        assert!(with
            .set
            .contains(&(OsString::from(PANE_VAR), OsString::from("7"))));
        let without = agent_overlay(None, true);
        assert!(!without.set.iter().any(|(k, _)| k == PANE_VAR));
        assert!(
            without.unset.contains(&OsString::from(PANE_VAR)),
            "an inherited pane number must not leak"
        );
    }
}
