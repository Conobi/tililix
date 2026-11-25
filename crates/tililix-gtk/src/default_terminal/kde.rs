//! KDE Plasma backend: the Terminal Emulator choice in `kdeglobals` (`[General]`
//! `TerminalService` + `TerminalApplication`), the two keys the Plasma KCM writes.

use std::ffi::OsStr;

use tililix_core::default_terminal::{desktop_tokens, valid_value, Prior, State};

use super::env::Env;
use super::exec_lookup::terminal_id_for_exec;
use super::run::run;
use super::{Backend, BackendStatus, Error};

/// Dispatch marker for `BackendIo::Kde`; the backend itself is the free functions below.
pub(crate) struct Kde;

const FILE: &str = "kdeglobals";
// i18n-ignore: kdeglobals group key
const GROUP: &str = "General";
const SERVICE: &str = "TerminalService";
const APPLICATION: &str = "TerminalApplication";
/// `kreadconfig6 --default` value that marks an absent key; an empty value prints empty.
const ABSENT: &str = "tililix-absent-3f7a";

/// Plasma is the running desktop and both KDE config tools are on `Env`'s path.
fn available(env: &Env) -> bool {
    desktop_tokens(&env.current_desktop)
        .iter()
        .any(|t| t == "KDE")
        && env.find_program("kreadconfig6").is_some()
        && env.find_program("kwriteconfig6").is_some()
}

/// One `kdeglobals` `[General]` key: `Unset` when absent, `Value("")` when present but empty.
async fn read_key(env: &Env, key: &str) -> Result<Prior, Error> {
    let prog = env
        .find_program("kreadconfig6")
        .ok_or_else(|| Error::Io("kreadconfig6 not found".into()))?;
    let words = [
        "--file",
        FILE,
        "--group",
        GROUP,
        "--key",
        key,
        "--default",
        ABSENT,
    ];
    let args: Vec<&OsStr> = words.iter().map(OsStr::new).collect();
    let out = run(&prog, &args, env.run_timeout).await?;
    if !out.success {
        return Err(Error::Io(format!("kreadconfig6 failed for {key}")));
    }
    let value = out.stdout.trim_end_matches(['\r', '\n']);
    Ok(if value == ABSENT {
        Prior::Unset
    } else {
        Prior::Value(value.to_owned())
    })
}

/// Same as [`probe`], with the `Exec` → desktop id lookup injectable for tests.
async fn probe_with(env: &Env, resolve: &dyn Fn(&str) -> Option<String>) -> Option<BackendStatus> {
    if !available(env) {
        return None;
    }
    let service = match read_key(env, SERVICE).await.ok()? {
        Prior::Value(v) if !v.trim().is_empty() => Some(v.trim().to_owned()),
        _ => None,
    };
    let ours = format!("{}.desktop", env.app_id);
    let current_id = match &service {
        Some(id) => Some(id.clone()),
        None => match read_key(env, APPLICATION).await.ok()? {
            Prior::Value(exec) => resolve(&exec),
            Prior::Unset => None,
        },
    };
    Some(BackendStatus {
        backend: Backend::Kde,
        is_tililix: service.as_deref() == Some(ours.as_str()),
        current_id,
    })
}

/// `Some` when Plasma and both KDE config tools are present; `is_tililix` follows
/// `TerminalService` only (`TerminalApplication` just names the current terminal).
pub(crate) async fn probe(env: &Env) -> Option<BackendStatus> {
    probe_with(env, &terminal_id_for_exec).await
}

/// A prior value the state file can hold: empty, or passing `valid_value`.
fn storable(prior: &Prior) -> bool {
    match prior {
        Prior::Unset => true,
        Prior::Value(v) => v.is_empty() || valid_value(v),
    }
}

/// Saves both keys' current values (or "unset") into `state`; both or neither.
pub(crate) async fn capture(env: &Env, state: &mut State) -> Result<(), Error> {
    let service = read_key(env, SERVICE).await?;
    let application = read_key(env, APPLICATION).await?;
    if !storable(&service) || !storable(&application) {
        return Err(Error::Io(
            "the current KDE terminal setting cannot be saved".into(),
        ));
    }
    state.kde_service = Some(service);
    state.kde_application = Some(application);
    Ok(())
}

/// Writes (`Some`) or deletes (`None`) one key; the value goes after `--` so a leading `-`
/// is never read as an option. Values are validated before they reach the tool.
async fn write_key(env: &Env, key: &str, value: Option<&str>) -> Result<(), Error> {
    if let Some(v) = value {
        if !(v.is_empty() || valid_value(v)) {
            return Err(Error::Io(format!("unsafe value for {key}")));
        }
    }
    let prog = env
        .find_program("kwriteconfig6")
        .ok_or_else(|| Error::Io("kwriteconfig6 not found".into()))?;
    let words = ["--notify", "--file", FILE, "--group", GROUP, "--key", key];
    let mut args: Vec<&OsStr> = words.iter().map(OsStr::new).collect();
    match value {
        Some(v) => args.extend([OsStr::new("--"), OsStr::new(v)]),
        None => args.push(OsStr::new("--delete")),
    }
    let out = run(&prog, &args, env.run_timeout).await?;
    if out.success {
        Ok(())
    } else {
        Err(Error::Io(format!("kwriteconfig6 failed for {key}")))
    }
}

/// Writes `TerminalService` and `TerminalApplication` like the Plasma KCM, then reads both
/// back; `Error::Verify(Backend::Kde)` when either did not stick.
pub(crate) async fn apply(env: &Env) -> Result<(), Error> {
    let exe = env
        .exe
        .as_deref()
        .and_then(|p| p.to_str())
        .filter(|e| !e.is_empty() && valid_value(e))
        .ok_or_else(|| Error::Io("Tililix has no usable executable".into()))?;
    let service = format!("{}.desktop", env.app_id);
    if !valid_value(&service) {
        return Err(Error::Io("unsafe desktop id".into()));
    }
    write_key(env, SERVICE, Some(&service)).await?;
    write_key(env, APPLICATION, Some(exe)).await?;
    let stuck = read_key(env, SERVICE).await? == Prior::Value(service)
        && read_key(env, APPLICATION).await? == Prior::Value(exe.to_owned());
    if stuck {
        Ok(())
    } else {
        Err(Error::Verify(Backend::Kde))
    }
}

/// Puts the saved values back; a key saved as unset is deleted; a key with no saved value
/// (this backend was not written) is left alone. Both keys are always tried; the first
/// failure is returned.
pub(crate) async fn rollback(env: &Env, state: &State) -> Result<(), Error> {
    let mut first_error = None;
    for (key, prior) in [
        (SERVICE, &state.kde_service),
        (APPLICATION, &state.kde_application),
    ] {
        let value = match prior {
            Some(Prior::Value(v)) => Some(v.as_str()),
            Some(Prior::Unset) => None,
            None => continue,
        };
        if let Err(e) = write_key(env, key, value).await {
            first_error.get_or_insert(e);
        }
    }
    first_error.map_or(Ok(()), Err)
}

/// Restore with no state file (the user picked Tililix in the KCM): deletes both keys when
/// `TerminalService` names Tililix, so the system default applies again; otherwise does nothing.
pub(crate) async fn restore_default(env: &Env) -> Result<(), Error> {
    match probe(env).await {
        Some(status) if status.is_tililix => {
            let unset = State {
                kde_service: Some(Prior::Unset),
                kde_application: Some(Prior::Unset),
                ..State::default()
            };
            rollback(env, &unset).await
        }
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::super::test_support::{block_on, serial, KWrite, Sandbox};
    use super::*;

    /// A sandbox's desktop id (`TEST_ID` + `.desktop`) and `exe`.
    const OURS: &str = "bi.cono.tililix.Test.desktop";
    const EXE: &str = "/usr/bin/tililix";

    #[test]
    fn probe_needs_the_kde_token() {
        let _serial = serial();
        let fx = Sandbox::new_kde("kde-token", "GNOME");
        assert!(block_on(probe(&fx.env)).is_none());
        let fx = Sandbox::new_kde("kde-token-lower", "kde");
        assert!(
            block_on(probe(&fx.env)).is_none(),
            "tokens are case-sensitive"
        );
    }

    #[test]
    fn probe_needs_both_tools() {
        let _serial = serial();
        let fx = Sandbox::new_kde("kde-tools", "KDE");
        fx.remove_kde_tools();
        assert!(block_on(probe(&fx.env)).is_none());
    }

    #[test]
    fn probe_accepts_kde_among_several_tokens() {
        let _serial = serial();
        let fx = Sandbox::new_kde("kde-many", "ubuntu:KDE");
        let status = block_on(probe(&fx.env)).expect("available");
        assert_eq!(status.backend, Backend::Kde);
    }

    #[test]
    fn status_follows_terminal_service_only() {
        let _serial = serial();
        let fx = Sandbox::new_kde("kde-status", "KDE");
        fx.put("TerminalService", "org.kde.konsole.desktop");
        fx.put("TerminalApplication", "konsole");
        let status = block_on(probe(&fx.env)).expect("available");
        assert!(!status.is_tililix);
        assert_eq!(
            status.current_id.as_deref(),
            Some("org.kde.konsole.desktop")
        );

        let fx = Sandbox::new_kde("kde-status-ours", "KDE");
        fx.put("TerminalService", OURS);
        fx.put("TerminalApplication", "konsole");
        let status = block_on(probe(&fx.env)).expect("available");
        assert!(status.is_tililix, "TerminalApplication must not matter");
    }

    #[test]
    fn status_with_no_service_is_not_tililix() {
        let _serial = serial();
        let fx = Sandbox::new_kde("kde-status-empty", "KDE");
        fx.put("TerminalService", "");
        let status = block_on(probe(&fx.env)).expect("available");
        assert!(!status.is_tililix);
    }

    #[test]
    fn display_falls_back_to_terminal_application() {
        let _serial = serial();
        let fx = Sandbox::new_kde("kde-fallback", "KDE");
        fx.put("TerminalApplication", "konsole");
        let status = block_on(probe_with(&fx.env, &|exec| {
            (exec == "konsole").then(|| "org.kde.konsole.desktop".to_owned())
        }))
        .expect("available");
        assert!(!status.is_tililix);
        assert_eq!(
            status.current_id.as_deref(),
            Some("org.kde.konsole.desktop")
        );
    }

    #[test]
    fn capture_distinguishes_absent_empty_and_value() {
        let _serial = serial();
        let fx = Sandbox::new_kde("kde-capture", "KDE");
        fx.put("TerminalService", "org.kde.konsole.desktop");
        fx.put("TerminalApplication", "");
        let mut state = State::default();
        block_on(capture(&fx.env, &mut state)).expect("capture");
        assert_eq!(
            state.kde_service,
            Some(Prior::Value("org.kde.konsole.desktop".into()))
        );
        assert_eq!(state.kde_application, Some(Prior::Value(String::new())));

        let fx = Sandbox::new_kde("kde-capture-absent", "KDE");
        let mut state = State::default();
        block_on(capture(&fx.env, &mut state)).expect("capture");
        assert_eq!(state.kde_service, Some(Prior::Unset));
        assert_eq!(state.kde_application, Some(Prior::Unset));
    }

    #[test]
    fn capture_refuses_an_unusable_prior_value() {
        let _serial = serial();
        let fx = Sandbox::new_kde("kde-capture-bad", "KDE");
        fx.put("TerminalService", &"x".repeat(300));
        let mut state = State::default();
        assert!(block_on(capture(&fx.env, &mut state)).is_err());
        assert_eq!(state.kde_service, None, "nothing half-captured");
    }

    #[test]
    fn apply_writes_both_keys_with_notify_and_verifies() {
        let _serial = serial();
        let fx = Sandbox::new_kde("kde-apply", "KDE");
        fx.put("TerminalService", "org.kde.konsole.desktop");
        block_on(apply(&fx.env)).expect("apply");
        assert_eq!(fx.get("TerminalService").as_deref(), Some(OURS));
        assert_eq!(fx.get("TerminalApplication").as_deref(), Some(EXE));
        assert!(fx.calls().contains("--notify"));
        assert!(fx.calls().contains(&format!("-- {OURS}")));
    }

    #[test]
    fn apply_detects_a_write_that_did_not_stick() {
        let _serial = serial();
        let fx = Sandbox::new_kde("kde-apply-ignored", "KDE");
        fx.set_kwrite(KWrite::IgnoreKey("TerminalApplication"));
        let err = block_on(apply(&fx.env)).expect_err("verify must fail");
        assert!(matches!(err, Error::Verify(Backend::Kde)));
    }

    #[test]
    fn apply_reports_a_failing_tool() {
        let _serial = serial();
        let fx = Sandbox::new_kde("kde-apply-fail", "KDE");
        fx.set_kwrite(KWrite::FailAll);
        assert!(block_on(apply(&fx.env)).is_err());
    }

    #[test]
    fn apply_refuses_an_unsafe_executable_without_calling_the_tool() {
        let _serial = serial();
        let mut fx = Sandbox::new_kde("kde-apply-unsafe", "KDE");
        fx.env.exe = Some("tililix\n--delete".into());
        assert!(block_on(apply(&fx.env)).is_err());
        assert!(fx.calls().is_empty(), "no kwriteconfig6 call");
        fx.env.exe = None;
        assert!(block_on(apply(&fx.env)).is_err());
    }

    #[test]
    fn rollback_restores_saved_values_and_deletes_unset_ones() {
        let _serial = serial();
        let fx = Sandbox::new_kde("kde-rollback", "KDE");
        fx.put("TerminalService", OURS);
        fx.put("TerminalApplication", EXE);
        let state = State {
            kde_service: Some(Prior::Value("org.kde.konsole.desktop".into())),
            kde_application: Some(Prior::Unset),
            ..State::default()
        };
        block_on(rollback(&fx.env, &state)).expect("rollback");
        assert_eq!(
            fx.get("TerminalService").as_deref(),
            Some("org.kde.konsole.desktop")
        );
        assert_eq!(fx.get("TerminalApplication"), None);
        assert!(fx.calls().contains("--delete"));
    }

    #[test]
    fn rollback_restores_an_empty_prior_as_empty() {
        let _serial = serial();
        let fx = Sandbox::new_kde("kde-rollback-empty", "KDE");
        fx.put("TerminalApplication", EXE);
        let state = State {
            kde_application: Some(Prior::Value(String::new())),
            ..State::default()
        };
        block_on(rollback(&fx.env, &state)).expect("rollback");
        assert_eq!(fx.get("TerminalApplication").as_deref(), Some(""));
    }

    #[test]
    fn rollback_leaves_keys_with_no_saved_value_alone() {
        let _serial = serial();
        let fx = Sandbox::new_kde("kde-rollback-none", "KDE");
        fx.put("TerminalService", OURS);
        fx.put("TerminalApplication", EXE);
        block_on(rollback(&fx.env, &State::default())).expect("rollback");
        assert_eq!(fx.get("TerminalService").as_deref(), Some(OURS));
        assert_eq!(fx.get("TerminalApplication").as_deref(), Some(EXE));
        assert!(fx.calls().is_empty(), "no kwriteconfig6 call");
    }

    #[test]
    fn restore_default_deletes_both_keys_only_while_tililix_is_the_service() {
        let _serial = serial();
        let fx = Sandbox::new_kde("kde-restore-default", "KDE");
        fx.put("TerminalService", OURS);
        fx.put("TerminalApplication", EXE);
        block_on(restore_default(&fx.env)).expect("restore default");
        assert_eq!(fx.get("TerminalService"), None);
        assert_eq!(fx.get("TerminalApplication"), None);

        let other = Sandbox::new_kde("kde-restore-default-other", "KDE");
        other.put("TerminalService", "org.kde.konsole.desktop");
        other.put("TerminalApplication", "konsole");
        block_on(restore_default(&other.env)).expect("nothing to do");
        assert_eq!(
            other.get("TerminalService").as_deref(),
            Some("org.kde.konsole.desktop")
        );
        assert_eq!(other.get("TerminalApplication").as_deref(), Some("konsole"));
        assert!(other.calls().is_empty(), "no kwriteconfig6 call");
    }

    #[test]
    fn rollback_tries_both_keys_and_reports_a_failure() {
        let _serial = serial();
        let fx = Sandbox::new_kde("kde-rollback-fail", "KDE");
        fx.put("TerminalService", OURS);
        fx.set_kwrite(KWrite::FailAll);
        let unset = State {
            kde_service: Some(Prior::Unset),
            kde_application: Some(Prior::Unset),
            ..State::default()
        };
        assert!(block_on(rollback(&fx.env, &unset)).is_err());
        assert_eq!(
            fx.calls().matches("kwriteconfig6").count(),
            2,
            "second key still tried"
        );
    }

    #[test]
    fn rollback_refuses_an_unsafe_saved_value() {
        let _serial = serial();
        let fx = Sandbox::new_kde("kde-rollback-unsafe", "KDE");
        let state = State {
            kde_service: Some(Prior::Value("a\nb".into())),
            ..State::default()
        };
        assert!(block_on(rollback(&fx.env, &state)).is_err());
        assert!(!fx.calls().contains("a\nb"));
    }
}
