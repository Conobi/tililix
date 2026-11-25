//! The make-default and restore sequences end to end, over fake `xdg-terminal-exec` programs
//! in a temp tree. Needs no display.

use std::os::unix::fs::{symlink, PermissionsExt};

use super::test_support::{block_on, serial, KWrite, Sandbox, TEST_ID};
use super::*;

const LIST: &str = "xdg-terminals.list";
const OTHER: &str = "org.example.Other.desktop";

fn status_of(sandbox: &Sandbox) -> Status {
    block_on(status(&sandbox.env))
}

#[test]
fn make_default_then_restore_returns_the_exact_original_bytes() {
    let _serial = serial();
    let cases: [(&str, &[u8]); 3] = [
        (
            "dash",
            b"# mine\n-org.gnome.Console.desktop\nfoo.desktop:new-window\n",
        ),
        ("comments", b"# only comments\n\n# here\n"),
        ("crlf-no-newline", b"a.desktop\r\n+b.desktop"),
    ];
    for (case, original) in cases {
        let sandbox = Sandbox::new(&format!("exact-{case}"), "");
        sandbox.install_list_reader();
        sandbox.write_config(LIST, original);
        assert!(!status_of(&sandbox).is_default(), "{case}");

        block_on(make_default(&sandbox.env)).unwrap_or_else(|e| panic!("{case}: {e:?}"));
        let after = status_of(&sandbox);
        assert!(after.is_default() && after.has_state, "{case}: {after:?}");
        let text = String::from_utf8(sandbox.read_config(LIST).expect("list")).expect("utf8");
        assert!(
            text.starts_with(&format!("{TEST_ID}.desktop")),
            "{case}: {text:?}"
        );

        block_on(restore(&sandbox.env)).unwrap_or_else(|e| panic!("{case}: {e:?}"));
        assert_eq!(
            sandbox.read_config(LIST).as_deref(),
            Some(original),
            "{case}"
        );
        let back = status_of(&sandbox);
        assert!(!back.has_state && !back.is_default(), "{case}: {back:?}");
    }
}

#[test]
fn a_missing_list_is_created_then_deleted_and_the_folder_is_private() {
    let _serial = serial();
    let sandbox = Sandbox::new("missing", "ubuntu:GNOME");
    sandbox.install_list_reader();
    std::fs::remove_dir(sandbox.root.join("config")).expect("rm empty dir");
    block_on(make_default(&sandbox.env)).expect("made default");
    let mode = |path: std::path::PathBuf| {
        std::fs::metadata(path).expect("stat").permissions().mode() & 0o7777
    };
    assert_eq!(mode(sandbox.root.join("config")), 0o700);
    for name in [
        LIST,
        "ubuntu-xdg-terminals.list",
        "gnome-xdg-terminals.list",
    ] {
        assert!(sandbox.read_config(name).is_some(), "{name} created");
        assert_eq!(mode(sandbox.config(name)), 0o644, "{name}");
    }
    block_on(restore(&sandbox.env)).expect("restored");
    for name in [
        LIST,
        "ubuntu-xdg-terminals.list",
        "gnome-xdg-terminals.list",
    ] {
        assert_eq!(sandbox.read_config(name), None, "{name} deleted");
    }
}

#[test]
fn restore_after_an_external_edit_removes_only_our_line() {
    let _serial = serial();
    let sandbox = Sandbox::new("edited", "");
    sandbox.install_list_reader();
    sandbox.write_config(LIST, b"keep.desktop\n");
    block_on(make_default(&sandbox.env)).expect("made default");
    let mut edited = sandbox.read_config(LIST).expect("list");
    edited.extend_from_slice(b"added.desktop\n");
    sandbox.write_config(LIST, &edited);
    block_on(restore(&sandbox.env)).expect("restored");
    assert_eq!(
        sandbox.read_config(LIST),
        Some(b"keep.desktop\nadded.desktop\n".to_vec())
    );
    assert!(!status_of(&sandbox).has_state);
}

#[test]
fn a_symlinked_list_is_refused_before_anything_changes() {
    let _serial = serial();
    let sandbox = Sandbox::new("symlinked", "");
    sandbox.install_list_reader();
    let target = sandbox.root.join("managed");
    std::fs::write(&target, "managed.desktop\n").expect("write");
    symlink(&target, sandbox.config(LIST)).expect("symlink");
    assert_eq!(block_on(make_default(&sandbox.env)), Err(Error::Symlinked));
    assert_eq!(std::fs::read(&target).expect("read"), b"managed.desktop\n");
    assert!(std::fs::symlink_metadata(sandbox.config(LIST))
        .expect("lstat")
        .file_type()
        .is_symlink());
    assert!(
        !status_of(&sandbox).has_state,
        "no state for a change never made"
    );
}

#[test]
fn an_xdg_terminal_exec_without_print_id_is_skipped_and_never_launches_a_terminal() {
    let _serial = serial();
    let sandbox = Sandbox::new("no-print-id", "GNOME");
    let marker = sandbox.install_without_print_id();
    sandbox.write_config(LIST, b"keep.desktop\n");
    assert!(!status_of(&sandbox).supported());
    assert!(block_on(make_default(&sandbox.env)).is_err());
    assert!(!marker.exists(), "a terminal was launched");
    assert_eq!(sandbox.read_config(LIST), Some(b"keep.desktop\n".to_vec()));
    assert!(!status_of(&sandbox).has_state);
}

#[test]
fn a_print_id_mismatch_rolls_back_and_deletes_the_state() {
    let _serial = serial();
    let sandbox = Sandbox::new("mismatch", "GNOME");
    sandbox.install_fixed(OTHER);
    sandbox.write_config(LIST, b"keep.desktop\n");
    assert_eq!(
        block_on(make_default(&sandbox.env)),
        Err(Error::Verify(Backend::Xdg))
    );
    assert_eq!(sandbox.read_config(LIST), Some(b"keep.desktop\n".to_vec()));
    assert_eq!(sandbox.read_config("gnome-xdg-terminals.list"), None);
    assert!(!status_of(&sandbox).has_state);
}

#[test]
fn a_hung_program_is_a_failure_not_a_hang() {
    let _serial = serial();
    let mut sandbox = Sandbox::new("hung", "");
    sandbox.install_sleeper();
    sandbox.env.run_timeout = std::time::Duration::from_millis(200);
    assert!(
        !status_of(&sandbox).supported(),
        "a probe that times out is unavailable"
    );
    assert!(matches!(
        block_on(make_default(&sandbox.env)),
        Err(Error::Io(_))
    ));
    assert_eq!(sandbox.read_config(LIST), None, "nothing written");
}

#[test]
fn a_failed_rollback_keeps_the_state_and_restore_can_retry() {
    let _serial = serial();
    let sandbox = Sandbox::new("rollback-fails", "");
    if !sandbox.read_only_is_enforced() {
        println!("SKIPPED: read-only directories are not enforced here (running as root?)");
        return;
    }
    sandbox.install_locker();
    sandbox.write_config(LIST, b"keep.desktop\n");
    assert_eq!(
        block_on(make_default(&sandbox.env)),
        Err(Error::RollbackIncomplete)
    );
    assert!(
        status_of(&sandbox).has_state,
        "the state survives so Restore can retry"
    );
    assert_ne!(
        sandbox.read_config(LIST),
        Some(b"keep.desktop\n".to_vec()),
        "still our edit"
    );

    std::fs::set_permissions(
        sandbox.root.join("config"),
        std::fs::Permissions::from_mode(0o755),
    )
    .expect("unlock");
    block_on(restore(&sandbox.env)).expect("the retry works");
    assert_eq!(sandbox.read_config(LIST), Some(b"keep.desktop\n".to_vec()));
    assert!(!status_of(&sandbox).has_state);
}

#[test]
fn a_second_make_default_while_already_default_keeps_the_oldest_state() {
    let _serial = serial();
    let sandbox = Sandbox::new("twice", "");
    sandbox.install_list_reader();
    sandbox.write_config(LIST, b"keep.desktop\n");
    block_on(make_default(&sandbox.env)).expect("first");
    let state_file = state_file::path(&sandbox.env);
    let first = std::fs::read(&state_file).expect("state");
    let list = sandbox.read_config(LIST);
    block_on(make_default(&sandbox.env)).expect("second is a no-op");
    assert_eq!(std::fs::read(&state_file).expect("state"), first);
    assert_eq!(sandbox.read_config(LIST), list);
    block_on(restore(&sandbox.env)).expect("restored");
    assert_eq!(sandbox.read_config(LIST), Some(b"keep.desktop\n".to_vec()));
}

#[test]
fn restore_default_without_state_removes_our_hand_written_line() {
    let _serial = serial();
    let sandbox = Sandbox::new("no-state", "");
    sandbox.install_list_reader();
    sandbox.write_config(
        LIST,
        format!("{TEST_ID}.desktop\nother.desktop\n").as_bytes(),
    );
    let before = status_of(&sandbox);
    assert!(before.is_default() && !before.has_state);
    block_on(restore(&sandbox.env)).expect("restored");
    assert_eq!(sandbox.read_config(LIST), Some(b"other.desktop\n".to_vec()));
}

#[test]
fn without_a_usable_identity_nothing_is_supported_and_nothing_is_written() {
    let _serial = serial();
    let mut sandbox = Sandbox::new("unusable", "");
    sandbox.install_list_reader();
    sandbox.env.exe = None;
    assert!(!status_of(&sandbox).supported());
    assert!(matches!(
        block_on(make_default(&sandbox.env)),
        Err(Error::Io(_))
    ));
    assert!(matches!(block_on(restore(&sandbox.env)), Err(Error::Io(_))));
    assert_eq!(sandbox.read_config(LIST), None);
}

#[test]
fn inside_a_flatpak_sandbox_nothing_is_supported_and_nothing_is_written() {
    let _serial = serial();
    let sandbox = Sandbox::new("flatpak", "");
    sandbox.install_list_reader();
    assert!(
        status_of(&sandbox).supported(),
        "no flatpak-info: unchanged"
    );
    std::fs::write(&sandbox.env.flatpak_info, "[Application]\n").expect("flatpak-info");
    assert!(!status_of(&sandbox).supported());
    assert!(matches!(
        block_on(make_default(&sandbox.env)),
        Err(Error::Io(_))
    ));
    assert_eq!(sandbox.read_config(LIST), None);
}

/// Tililix first, then something else put the previous default back behind its back.
#[test]
fn a_second_use_tililix_after_an_external_revert_keeps_the_oldest_state() {
    let _serial = serial();
    let sandbox = Sandbox::new_kde("revert", "KDE");
    sandbox.install_list_reader();
    sandbox.write_config(LIST, b"keep.desktop\n");
    sandbox.put("TerminalService", "org.kde.konsole.desktop");
    block_on(make_default(&sandbox.env)).expect("first");
    // KDE changes back; xdg still lists Tililix first.
    sandbox.put("TerminalService", "org.kde.konsole.desktop");
    assert!(!status_of(&sandbox).is_default());
    block_on(make_default(&sandbox.env)).expect("second");
    assert!(status_of(&sandbox).is_default());
    block_on(restore(&sandbox.env)).expect("restored");
    assert_eq!(sandbox.read_config(LIST), Some(b"keep.desktop\n".to_vec()));
    assert_eq!(
        sandbox.get("TerminalService").as_deref(),
        Some("org.kde.konsole.desktop")
    );
    assert!(!status_of(&sandbox).has_state);
}

#[test]
fn a_failed_second_attempt_leaves_the_old_state_file_byte_identical() {
    let _serial = serial();
    let sandbox = Sandbox::new_kde("second-fails", "KDE");
    sandbox.install_list_reader();
    sandbox.write_config(LIST, b"keep.desktop\n");
    sandbox.put("TerminalService", "org.kde.konsole.desktop");
    block_on(make_default(&sandbox.env)).expect("first");
    let old = std::fs::read(sandbox.state_file()).expect("state");
    sandbox.put("TerminalService", "org.kde.konsole.desktop");
    sandbox.put("TerminalApplication", "konsole");
    sandbox.set_kwrite(KWrite::IgnoreKey("TerminalApplication"));
    assert_eq!(
        block_on(make_default(&sandbox.env)),
        Err(Error::Verify(Backend::Kde))
    );
    assert_eq!(std::fs::read(sandbox.state_file()).expect("state"), old);
    assert_eq!(
        sandbox.get("TerminalService").as_deref(),
        Some("org.kde.konsole.desktop"),
        "KDE back to its value from just before the attempt"
    );
}

#[test]
fn a_failed_first_attempt_with_kde_leaves_no_state_file() {
    let _serial = serial();
    let sandbox = Sandbox::new_kde("first-fails", "KDE");
    sandbox.install_list_reader();
    sandbox.set_kwrite(KWrite::IgnoreKey("TerminalApplication"));
    assert!(block_on(make_default(&sandbox.env)).is_err());
    assert!(!sandbox.state_file().exists());
}

#[test]
fn a_state_kept_after_a_failed_rollback_is_not_overwritten() {
    let _serial = serial();
    let sandbox = Sandbox::new("kept-state", "");
    if !sandbox.read_only_is_enforced() {
        println!("SKIPPED: read-only directories are not enforced here (running as root?)");
        return;
    }
    sandbox.install_locker();
    sandbox.write_config(LIST, b"keep.desktop\n");
    assert_eq!(
        block_on(make_default(&sandbox.env)),
        Err(Error::RollbackIncomplete)
    );
    let kept = std::fs::read(sandbox.state_file()).expect("state kept");
    // Our edit stays in the list; a second click captures a list that already names us.
    std::fs::set_permissions(
        sandbox.root.join("config"),
        std::fs::Permissions::from_mode(0o755),
    )
    .expect("unlock");
    sandbox.install_fixed(OTHER);
    let _ = block_on(make_default(&sandbox.env));
    assert_eq!(std::fs::read(sandbox.state_file()).expect("state"), kept);
    sandbox.install_list_reader();
    block_on(restore(&sandbox.env)).expect("restored");
    assert_eq!(sandbox.read_config(LIST), Some(b"keep.desktop\n".to_vec()));
}
