//! `make_default` / `restore` with the `kde` backend, run against fake KDE tools.

use super::test_support::{block_on, exists, serial, KWrite, Sandbox};
use super::{make_default, restore, status, Backend, Error};

/// `TEST_ID` plus `.desktop`, and the sandbox's `exe`.
const OURS: &str = "bi.cono.tililix.Test.desktop";
const EXE: &str = "/usr/bin/tililix";

fn backends(fx: &Sandbox) -> Vec<Backend> {
    block_on(status(&fx.env))
        .backends
        .iter()
        .map(|b| b.backend)
        .collect()
}

#[test]
fn kde_alone_round_trips_prior_values() {
    let _serial = serial();
    let fx = Sandbox::new_kde("seq-kde-roundtrip", "KDE");
    fx.put("TerminalService", "org.kde.konsole.desktop");
    fx.put("TerminalApplication", "konsole");

    let before = block_on(status(&fx.env));
    assert_eq!(backends(&fx), vec![Backend::Kde]);
    assert!(!before.is_default());
    assert!(!before.has_state);

    block_on(make_default(&fx.env)).expect("make default");
    assert_eq!(fx.get("TerminalService").as_deref(), Some(OURS));
    assert_eq!(fx.get("TerminalApplication").as_deref(), Some(EXE));
    let after = block_on(status(&fx.env));
    assert!(after.is_default());
    assert!(after.has_state, "the kde priors are in the state file");
    assert!(exists(&fx.state_file()));

    block_on(restore(&fx.env)).expect("restore");
    assert_eq!(
        fx.get("TerminalService").as_deref(),
        Some("org.kde.konsole.desktop")
    );
    assert_eq!(fx.get("TerminalApplication").as_deref(), Some("konsole"));
    assert!(
        !exists(&fx.state_file()),
        "state removed after a clean restore"
    );
    assert!(!block_on(status(&fx.env)).has_state);
}

#[test]
fn kde_alone_restores_absent_keys_by_deleting_them() {
    let _serial = serial();
    let fx = Sandbox::new_kde("seq-kde-absent", "KDE");
    block_on(make_default(&fx.env)).expect("make default");
    block_on(restore(&fx.env)).expect("restore");
    assert_eq!(fx.get("TerminalService"), None);
    assert_eq!(fx.get("TerminalApplication"), None);
    assert!(fx.calls().contains("--delete"));
}

#[test]
fn picked_in_the_kcm_restores_to_default_without_state() {
    let _serial = serial();
    let fx = Sandbox::new_kde("seq-kde-nostate", "KDE");
    fx.put("TerminalService", OURS);
    fx.put("TerminalApplication", EXE);
    let before = block_on(status(&fx.env));
    assert!(before.is_default());
    assert!(!before.has_state, "button reads Restore Default");

    block_on(restore(&fx.env)).expect("restore");
    assert_eq!(fx.get("TerminalService"), None);
    assert_eq!(fx.get("TerminalApplication"), None);
}

#[test]
fn a_failed_kde_write_leaves_the_prior_values_and_no_state() {
    let _serial = serial();
    let fx = Sandbox::new_kde("seq-kde-fail", "KDE");
    fx.put("TerminalService", "org.kde.konsole.desktop");
    fx.put("TerminalApplication", "konsole");
    fx.set_kwrite(KWrite::IgnoreKey("TerminalApplication"));
    let err = block_on(make_default(&fx.env)).expect_err("verify fails");
    assert!(matches!(err, Error::Verify(Backend::Kde)));
    assert_eq!(
        fx.get("TerminalService").as_deref(),
        Some("org.kde.konsole.desktop")
    );
    assert_eq!(fx.get("TerminalApplication").as_deref(), Some("konsole"));
    assert!(!exists(&fx.state_file()));
}

const LIST_ORIGINAL: &str =
    "# my terminals\n-org.example.Hidden.desktop\norg.gnome.Ptyxis.desktop\n";

fn xdg_fixture(name: &str) -> Sandbox {
    let fx = Sandbox::new_kde(name, "KDE");
    fx.install_list_reader();
    std::fs::create_dir_all(&fx.env.config_home).expect("config home");
    std::fs::write(fx.config("xdg-terminals.list"), LIST_ORIGINAL).expect("list");
    fx.put("TerminalService", "org.kde.konsole.desktop");
    fx.put("TerminalApplication", "konsole");
    fx
}

#[test]
fn xdg_and_kde_make_default_and_restore_together() {
    let _serial = serial();
    let fx = xdg_fixture("seq-both");
    assert_eq!(backends(&fx), vec![Backend::Xdg, Backend::Kde]);

    block_on(make_default(&fx.env)).expect("make default");
    let list = std::fs::read_to_string(fx.config("xdg-terminals.list")).expect("list");
    assert!(list.starts_with(OURS), "xdg entry first: {list}");
    assert_eq!(fx.get("TerminalService").as_deref(), Some(OURS));
    assert!(block_on(status(&fx.env)).is_default());

    block_on(restore(&fx.env)).expect("restore");
    assert_eq!(
        std::fs::read(fx.config("xdg-terminals.list")).expect("list"),
        LIST_ORIGINAL.as_bytes()
    );
    assert!(
        !exists(&fx.config("kde-xdg-terminals.list")),
        "created file is deleted again"
    );
    assert_eq!(
        fx.get("TerminalService").as_deref(),
        Some("org.kde.konsole.desktop")
    );
    assert!(!exists(&fx.state_file()));
}

#[test]
fn a_kde_verify_failure_rolls_back_xdg_and_kde() {
    let _serial = serial();
    let fx = xdg_fixture("seq-rollback");
    fx.set_kwrite(KWrite::IgnoreKey("TerminalApplication"));

    let err = block_on(make_default(&fx.env)).expect_err("kde verify fails");
    assert!(matches!(err, Error::Verify(Backend::Kde)));
    assert_eq!(
        std::fs::read(fx.config("xdg-terminals.list")).expect("list"),
        LIST_ORIGINAL.as_bytes(),
        "xdg step rolled back"
    );
    assert!(!exists(&fx.config("kde-xdg-terminals.list")));
    assert_eq!(
        fx.get("TerminalService").as_deref(),
        Some("org.kde.konsole.desktop")
    );
    assert_eq!(fx.get("TerminalApplication").as_deref(), Some("konsole"));
    assert!(
        !exists(&fx.state_file()),
        "state deleted after a complete rollback"
    );
}

#[test]
fn a_rollback_that_fails_keeps_the_state_file() {
    let _serial = serial();
    let fx = xdg_fixture("seq-rollback-fails");
    // The write that must fail is the verify-mismatch one; the rollback writes then fail too.
    fx.set_kwrite(KWrite::FailAll);
    let err = block_on(make_default(&fx.env)).expect_err("kde write fails");
    assert!(matches!(err, Error::RollbackIncomplete | Error::Io(_)));
    assert!(exists(&fx.state_file()), "Restore can retry");
    assert_eq!(
        std::fs::read(fx.config("xdg-terminals.list")).expect("list"),
        LIST_ORIGINAL.as_bytes(),
        "xdg still rolled back although kde could not be"
    );
}

#[test]
fn restore_continues_past_a_failing_backend_and_keeps_the_state() {
    let _serial = serial();
    let fx = xdg_fixture("seq-restore-continues");
    block_on(make_default(&fx.env)).expect("make default");

    fx.set_kwrite(KWrite::FailAll);
    assert!(block_on(restore(&fx.env)).is_err());
    assert_eq!(
        std::fs::read(fx.config("xdg-terminals.list")).expect("list"),
        LIST_ORIGINAL.as_bytes(),
        "kde ran first and failed; xdg was still restored"
    );
    assert_eq!(
        fx.get("TerminalService").as_deref(),
        Some(OURS),
        "kde untouched"
    );
    assert!(exists(&fx.state_file()), "kept so a retry is possible");

    fx.set_kwrite(KWrite::Normal);
    block_on(restore(&fx.env)).expect("retry");
    assert_eq!(
        fx.get("TerminalService").as_deref(),
        Some("org.kde.konsole.desktop")
    );
    assert_eq!(fx.get("TerminalApplication").as_deref(), Some("konsole"));
    assert!(!exists(&fx.state_file()));
}
