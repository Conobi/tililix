//! Cinnamon backend: `exec` / `exec-arg` of the GSettings schema behind Preferred Applications,
//! Ctrl+Alt+T and Alt+F2. All logic runs on an injected `gio::Settings` so tests never touch dconf.

use gio::prelude::*;
use tililix_core::default_terminal::{desktop_tokens, exec_matches, valid_value, Prior, State};

use super::env::Env;
use super::exec_lookup::terminal_id_for_exec;
use super::{Backend, BackendStatus, Error};

const SCHEMA: &str = "org.cinnamon.desktop.default-applications.terminal";
const EXEC: &str = "exec";
const EXEC_ARG: &str = "exec-arg";
/// Cinnamon's media-key and run-dialog paths append `-e`; Preferred Applications leaves
/// `exec-arg` untouched, so we set it ourselves.
const EXEC_ARG_VALUE: &str = "-e";

/// Dispatch marker for `BackendIo::Cinnamon`; the backend itself is the functions below.
pub(crate) struct Cinnamon;

/// `X-Cinnamon` is among the desktop tokens (case-sensitive).
fn token_present(env: &Env) -> bool {
    desktop_tokens(&env.current_desktop)
        .iter()
        .any(|t| t == "X-Cinnamon")
}

/// `None` unless the real schema is installed with both keys (recursive lookup, so
/// schemas under any `XDG_DATA_DIRS` entry count).
/// GSettings aborts the process on a missing schema or key, so nothing is opened by name.
fn open_real() -> Option<gio::Settings> {
    let schema = gio::SettingsSchemaSource::default()?.lookup(SCHEMA, true)?;
    (schema.has_key(EXEC) && schema.has_key(EXEC_ARG))
        .then(|| gio::Settings::new_full(&schema, None::<&gio::SettingsBackend>, None))
}

/// Status from `settings`; `exe` is Tililix's executable and `resolve` maps an `exec`
/// string to an installed terminal's desktop id (display only).
fn status_with(
    settings: &gio::Settings,
    exe: Option<&str>,
    resolve: &dyn Fn(&str) -> Option<String>,
) -> BackendStatus {
    let exec = settings.string(EXEC).to_string();
    BackendStatus {
        backend: Backend::Cinnamon,
        is_tililix: exe.is_some_and(|e| exec_matches(&exec, e)),
        current_id: resolve(&exec),
    }
}

/// `Some` on Cinnamon when the schema is installed; Tililix is the default when the first
/// word of `exec` has the same basename as its executable.
pub(crate) async fn probe(env: &Env) -> Option<BackendStatus> {
    if !token_present(env) {
        return None;
    }
    let settings = open_real()?;
    Some(status_with(&settings, exe_of(env), &terminal_id_for_exec))
}

const MEDIA_KEYS: &str = "org.cinnamon.desktop.keybindings.media-keys";
/// Cinnamon's "launch terminal" key; its default is `<Primary><Alt>t`.
const TERMINAL_KEY: &str = "terminal";

/// Whether Cinnamon's own terminal key is on Ctrl+Alt+T, which runs the `exec` this backend
/// sets, so the key opens Tililix once it is the default.
pub(crate) fn terminal_shortcut_follows() -> bool {
    let Some(schema) =
        gio::SettingsSchemaSource::default().and_then(|s| s.lookup(MEDIA_KEYS, true))
    else {
        return false;
    };
    schema.path().is_some()
        && schema.has_key(TERMINAL_KEY)
        && super::gnome_shortcut::binds_ctrl_alt_t(
            &gio::Settings::new_full(&schema, None::<&gio::SettingsBackend>, None),
            TERMINAL_KEY,
            super::gnome_shortcut::parse_accel,
        )
}

/// Tililix's executable as UTF-8, when it has one.
fn exe_of(env: &Env) -> Option<&str> {
    env.exe.as_deref().and_then(|p| p.to_str())
}

/// A prior value the state file can hold: empty, or passing `valid_value`.
fn prior_of(settings: &gio::Settings, key: &str) -> Result<Prior, Error> {
    match settings.user_value(key) {
        None => Ok(Prior::Unset),
        Some(v) => match v.get::<String>() {
            Some(s) if s.is_empty() || valid_value(&s) => Ok(Prior::Value(s)),
            _ => Err(Error::Io(format!(
                "the current value of {key} cannot be saved"
            ))),
        },
    }
}

/// Saves both keys' user values (`Unset` when the user never set them); both or neither.
fn capture_with(settings: &gio::Settings, state: &mut State) -> Result<(), Error> {
    let exec = prior_of(settings, EXEC)?;
    let exec_arg = prior_of(settings, EXEC_ARG)?;
    state.cinnamon_exec = Some(exec);
    state.cinnamon_exec_arg = Some(exec_arg);
    Ok(())
}

/// Writes `exec=<exe>`, `exec-arg=-e`, flushes, and reads both back.
fn apply_with(settings: &gio::Settings, exe: Option<&str>) -> Result<(), Error> {
    let exe = exe
        .filter(|e| !e.is_empty() && valid_value(e))
        .ok_or_else(|| Error::Io("Tililix has no usable executable".into()))?;
    if !settings.is_writable(EXEC) || !settings.is_writable(EXEC_ARG) {
        return Err(Error::Io("the Cinnamon terminal setting is locked".into()));
    }
    settings
        .set_string(EXEC, exe)
        .map_err(|e| Error::Io(e.to_string()))?;
    settings
        .set_string(EXEC_ARG, EXEC_ARG_VALUE)
        .map_err(|e| Error::Io(e.to_string()))?;
    gio::Settings::sync();
    let stuck =
        exec_matches(&settings.string(EXEC), exe) && settings.string(EXEC_ARG) == EXEC_ARG_VALUE;
    if stuck {
        Ok(())
    } else {
        Err(Error::Verify(Backend::Cinnamon))
    }
}

/// Restores saved values; keys saved as unset are reset, keys with no saved value (backend
/// not written) are left alone. Both keys are always tried; the first failure is returned.
fn rollback_with(settings: &gio::Settings, state: &State) -> Result<(), Error> {
    let mut first_error = None;
    for (key, prior) in [
        (EXEC, &state.cinnamon_exec),
        (EXEC_ARG, &state.cinnamon_exec_arg),
    ] {
        match prior {
            Some(Prior::Value(v)) if v.is_empty() || valid_value(v) => {
                if let Err(e) = settings.set_string(key, v) {
                    first_error.get_or_insert(Error::Io(e.to_string()));
                }
            }
            Some(Prior::Value(_)) => {
                first_error.get_or_insert(Error::Io(format!("unsafe saved value for {key}")));
            }
            Some(Prior::Unset) => settings.reset(key),
            None => {}
        }
    }
    gio::Settings::sync();
    first_error.map_or(Ok(()), Err)
}

/// Saves `exec` and `exec-arg` into `state`.
pub(crate) async fn capture(_env: &Env, state: &mut State) -> Result<(), Error> {
    let settings = open_real().ok_or_else(|| Error::Io("the Cinnamon schema vanished".into()))?;
    capture_with(&settings, state)
}

/// Makes Tililix the Cinnamon terminal and reads it back.
pub(crate) async fn apply(env: &Env) -> Result<(), Error> {
    let settings = open_real().ok_or_else(|| Error::Io("the Cinnamon schema vanished".into()))?;
    apply_with(&settings, exe_of(env))
}

/// Restores `state`'s values.
pub(crate) async fn rollback(_env: &Env, state: &State) -> Result<(), Error> {
    let settings = open_real().ok_or_else(|| Error::Io("the Cinnamon schema vanished".into()))?;
    rollback_with(&settings, state)
}

/// Restore with no state file: resets both keys while `exec` names Tililix, otherwise does
/// nothing.
fn restore_default_with(settings: &gio::Settings, exe: Option<&str>) -> Result<(), Error> {
    if !exe.is_some_and(|e| exec_matches(&settings.string(EXEC), e)) {
        return Ok(());
    }
    let unset = State {
        cinnamon_exec: Some(Prior::Unset),
        cinnamon_exec_arg: Some(Prior::Unset),
        ..State::default()
    };
    rollback_with(settings, &unset)
}

/// [`restore_default_with`] on the real schema.
pub(crate) async fn restore_default(env: &Env) -> Result<(), Error> {
    let settings = open_real().ok_or_else(|| Error::Io("the Cinnamon schema vanished".into()))?;
    restore_default_with(&settings, exe_of(env))
}

#[cfg(test)]
mod tests {
    use super::super::test_support::{serial, Sandbox};
    use super::*;

    const SCHEMA_XML: &str = r#"<schemalist>
  <schema id="org.cinnamon.desktop.default-applications.terminal"
          path="/org/cinnamon/desktop/applications/terminal/">
    <key name="exec" type="s"><default>'gnome-terminal'</default>
      <summary>exec</summary><description>exec</description></key>
    <key name="exec-arg" type="s"><default>'--'</default>
      <summary>arg</summary><description>arg</description></key>
  </schema>
</schemalist>"#;

    /// A settings object on a memory backend over a compiled copy of the schema.
    /// `None` (and a `SKIPPED:` line) when `glib-compile-schemas` is absent.
    pub(super) fn memory_settings(name: &str) -> Option<(Sandbox, gio::Settings)> {
        memory_settings_of(name, SCHEMA, SCHEMA_XML)
    }

    /// [`memory_settings`] for any schema `id` defined by `xml`.
    fn memory_settings_of(name: &str, id: &str, xml: &str) -> Option<(Sandbox, gio::Settings)> {
        let dir = Sandbox::new(name, "");
        std::fs::write(dir.root.join(format!("{id}.gschema.xml")), xml).expect("schema xml");
        let compiled = std::process::Command::new("glib-compile-schemas")
            .arg(&dir.root)
            .status()
            .map(|s| s.success())
            .unwrap_or(false);
        if !compiled {
            println!("SKIPPED: glib-compile-schemas not installed");
            return None;
        }
        let source = gio::SettingsSchemaSource::from_directory(&dir.root, None, false)
            .expect("schema source");
        let schema = source.lookup(id, false).expect("schema");
        let backend = gio::memory_settings_backend_new();
        let settings = gio::Settings::new_full(&schema, Some(&backend), None);
        Some((dir, settings))
    }

    fn never(_: &str) -> Option<String> {
        None
    }

    #[test]
    fn token_must_be_x_cinnamon() {
        let _serial = serial();
        let mut fx_env = Sandbox::new("cin-token", "X-Cinnamon");
        assert!(token_present(&fx_env.env));
        fx_env.env.current_desktop = "Cinnamon".into();
        assert!(!token_present(&fx_env.env));
        fx_env.env.current_desktop = "ubuntu:X-Cinnamon".into();
        assert!(token_present(&fx_env.env));
        fx_env.env.current_desktop = "x-cinnamon".into();
        assert!(!token_present(&fx_env.env));
    }

    #[test]
    fn status_matches_exec_by_basename() {
        let Some((_dir, settings)) = memory_settings("cin-status") else {
            return;
        };
        let other = status_with(&settings, Some("tililix"), &never);
        assert!(!other.is_tililix, "schema default is gnome-terminal");

        settings
            .set_string(EXEC, "/usr/bin/tililix --flag")
            .expect("set");
        let ours = status_with(&settings, Some("tililix"), &never);
        assert!(ours.is_tililix);
        assert_eq!(ours.backend, Backend::Cinnamon);

        assert!(
            !status_with(&settings, None, &never).is_tililix,
            "no exe, never ours"
        );
    }

    #[test]
    fn status_resolves_the_current_terminal_for_display() {
        let Some((_dir, settings)) = memory_settings("cin-display") else {
            return;
        };
        let s = status_with(&settings, Some("tililix"), &|exec| {
            (exec == "gnome-terminal").then(|| "org.gnome.Terminal.desktop".to_owned())
        });
        assert_eq!(s.current_id.as_deref(), Some("org.gnome.Terminal.desktop"));
    }

    #[test]
    fn capture_maps_no_user_value_to_unset() {
        let Some((_dir, settings)) = memory_settings("cin-capture") else {
            return;
        };
        let mut state = State::default();
        capture_with(&settings, &mut state).expect("capture");
        assert_eq!(state.cinnamon_exec, Some(Prior::Unset));
        assert_eq!(state.cinnamon_exec_arg, Some(Prior::Unset));

        settings.set_string(EXEC, "kitty").expect("set");
        settings.set_string(EXEC_ARG, "--").expect("set");
        capture_with(&settings, &mut state).expect("capture");
        assert_eq!(state.cinnamon_exec, Some(Prior::Value("kitty".into())));
        assert_eq!(state.cinnamon_exec_arg, Some(Prior::Value("--".into())));
    }

    #[test]
    fn capture_refuses_an_unusable_prior() {
        let Some((_dir, settings)) = memory_settings("cin-capture-bad") else {
            return;
        };
        settings.set_string(EXEC, "a\nb").expect("set");
        let mut state = State::default();
        assert!(capture_with(&settings, &mut state).is_err());
        assert_eq!(state.cinnamon_exec, None);
    }

    #[test]
    fn apply_sets_both_keys_and_verifies() {
        let Some((_dir, settings)) = memory_settings("cin-apply") else {
            return;
        };
        apply_with(&settings, Some("tililix")).expect("apply");
        assert_eq!(settings.string(EXEC), "tililix");
        assert_eq!(settings.string(EXEC_ARG), "-e");
        assert!(status_with(&settings, Some("tililix"), &never).is_tililix);
    }

    #[test]
    fn apply_refuses_an_unsafe_or_missing_executable() {
        let Some((_dir, settings)) = memory_settings("cin-apply-bad") else {
            return;
        };
        assert!(apply_with(&settings, Some("t\nx")).is_err());
        assert!(apply_with(&settings, Some("")).is_err());
        assert!(apply_with(&settings, None).is_err());
        assert!(settings.user_value(EXEC).is_none(), "nothing written");
    }

    #[test]
    fn rollback_puts_values_back_and_resets_unset_keys() {
        let Some((_dir, settings)) = memory_settings("cin-rollback") else {
            return;
        };
        apply_with(&settings, Some("tililix")).expect("apply");
        let state = State {
            cinnamon_exec: Some(Prior::Value("kitty".into())),
            cinnamon_exec_arg: Some(Prior::Unset),
            ..State::default()
        };
        rollback_with(&settings, &state).expect("rollback");
        assert_eq!(settings.string(EXEC), "kitty");
        assert!(
            settings.user_value(EXEC_ARG).is_none(),
            "reset, not set to the default"
        );
    }

    #[test]
    fn rollback_leaves_keys_with_no_saved_value_alone() {
        let Some((_dir, settings)) = memory_settings("cin-rollback-none") else {
            return;
        };
        apply_with(&settings, Some("tililix")).expect("apply");
        rollback_with(&settings, &State::default()).expect("rollback");
        assert_eq!(settings.string(EXEC), "tililix");
        assert_eq!(settings.string(EXEC_ARG), "-e");
    }

    #[test]
    fn restore_default_resets_both_keys_only_while_tililix_is_the_exec() {
        let Some((_dir, settings)) = memory_settings("cin-restore-default") else {
            return;
        };
        apply_with(&settings, Some("tililix")).expect("apply");
        restore_default_with(&settings, Some("tililix")).expect("restore default");
        assert!(settings.user_value(EXEC).is_none());
        assert!(settings.user_value(EXEC_ARG).is_none());

        settings.set_string(EXEC, "kitty").expect("set");
        restore_default_with(&settings, Some("tililix")).expect("nothing to do");
        assert_eq!(
            settings.string(EXEC),
            "kitty",
            "another terminal is left alone"
        );
        restore_default_with(&settings, None).expect("no exe, nothing to do");
        assert_eq!(settings.string(EXEC), "kitty");
    }

    #[test]
    fn rollback_refuses_an_unsafe_saved_value_but_still_resets_the_other() {
        let Some((_dir, settings)) = memory_settings("cin-rollback-bad") else {
            return;
        };
        apply_with(&settings, Some("tililix")).expect("apply");
        let state = State {
            cinnamon_exec: Some(Prior::Value("a\nb".into())),
            cinnamon_exec_arg: Some(Prior::Unset),
            ..State::default()
        };
        assert!(rollback_with(&settings, &state).is_err());
        assert_eq!(settings.string(EXEC), "tililix", "bad value never written");
        assert!(settings.user_value(EXEC_ARG).is_none());
    }

    #[test]
    fn the_terminal_key_follows_when_it_holds_ctrl_alt_t() {
        use super::super::gnome_shortcut::binds_ctrl_alt_t;
        use super::super::test_support::fake_parse;
        let xml = r#"<schemalist>
  <schema id="org.cinnamon.desktop.keybindings.media-keys"
          path="/org/cinnamon/desktop/keybindings/media-keys/">
    <key name="terminal" type="as"><default>['&lt;Primary&gt;&lt;Alt&gt;t']</default>
      <summary>t</summary><description>t</description></key>
  </schema>
</schemalist>"#;
        let Some((_dir, settings)) = memory_settings_of("cin-terminal-key", MEDIA_KEYS, xml) else {
            return;
        };
        assert!(
            binds_ctrl_alt_t(&settings, TERMINAL_KEY, fake_parse),
            "Cinnamon's default"
        );
        settings
            .set_strv(TERMINAL_KEY, ["<Super>t"])
            .expect("rebind");
        assert!(!binds_ctrl_alt_t(&settings, TERMINAL_KEY, fake_parse));
        settings
            .set_strv(TERMINAL_KEY, Vec::<&str>::new())
            .expect("unbind");
        assert!(!binds_ctrl_alt_t(&settings, TERMINAL_KEY, fake_parse));
        assert!(
            !binds_ctrl_alt_t(&settings, "no-such-key", fake_parse),
            "a missing key is no, not an abort"
        );
    }
}
