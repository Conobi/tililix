//! The `xtask` binary's behaviour, run as a real process.

use std::process::{Command, Output};

fn xtask(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_xtask"))
        .args(args)
        .output()
        .expect("run xtask")
}

fn stdout(o: &Output) -> String {
    String::from_utf8_lossy(&o.stdout).into_owned()
}

fn stderr(o: &Output) -> String {
    String::from_utf8_lossy(&o.stderr).into_owned()
}

/// Subcommands that are registered but not written yet.
const STUBS: [&str; 1] = ["diacritics"];

#[test]
fn every_stub_subcommand_says_it_is_not_implemented_and_fails() {
    for name in STUBS {
        let out = xtask(&[name]);
        assert_eq!(out.status.code(), Some(1), "{name}");
        assert_eq!(
            stderr(&out).trim(),
            format!("xtask {name}: not implemented yet")
        );
        assert!(stdout(&out).is_empty(), "{name} must not print on stdout");
    }
}

#[test]
fn the_check_flag_does_not_change_the_stub_outcome() {
    for name in STUBS {
        let out = xtask(&[name, "--check"]);
        assert_eq!(out.status.code(), Some(1), "{name} --check");
        assert!(stderr(&out).contains("not implemented yet"));
    }
}

#[test]
fn gen_unicode_rejects_unknown_flags() {
    let out = xtask(&["gen-unicode", "--force"]);
    assert_eq!(out.status.code(), Some(2));
    assert!(stderr(&out).contains("usage: cargo xtask gen-unicode [--check]"));
}

#[test]
fn refresh_emoji_vs_rejects_arguments() {
    let out = xtask(&["refresh-emoji-vs", "--now"]);
    assert_eq!(out.status.code(), Some(2));
    assert!(stderr(&out).contains("usage: cargo xtask refresh-emoji-vs"));
}

#[test]
fn fetch_test_data_rejects_arguments() {
    let out = xtask(&["fetch-test-data", "--all"]);
    assert_eq!(out.status.code(), Some(2));
    assert!(stderr(&out).contains("usage: cargo xtask fetch-test-data"));
}

#[test]
fn help_lists_the_four_subcommands_with_their_usage() {
    let out = xtask(&["help"]);
    assert_eq!(out.status.code(), Some(0));
    let text = stdout(&out);
    for usage in [
        "gen-unicode [--check]",
        "refresh-emoji-vs",
        "fetch-test-data",
        "diacritics [--check]",
    ] {
        assert!(text.contains(usage), "help lacks `{usage}`:\n{text}");
    }
}

#[test]
fn no_arguments_is_a_usage_error() {
    let out = xtask(&[]);
    assert_eq!(out.status.code(), Some(2));
    assert!(stderr(&out).contains("usage: cargo xtask"));
}

#[test]
fn an_unknown_command_is_a_usage_error() {
    let out = xtask(&["gen-unikode"]);
    assert_eq!(out.status.code(), Some(2));
    assert!(stderr(&out).contains("unknown command `gen-unikode`"));
}
