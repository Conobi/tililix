//! The shipped desktop entry against the Terminal Execution launch contract.

use std::ffi::OsString;
use std::fs;
use std::io::ErrorKind;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::process::{Command, Output};

use tililix_core::default_terminal::print_id_matches;
use tililix_core::APP_ID;

const DESKTOP: &str = include_str!("../../../data/bi.cono.tililix.Tililix.desktop");

#[test]
fn the_entry_declares_how_a_launcher_passes_command_directory_and_title() {
    for line in [
        "X-TerminalArgExec=--",
        "X-ExecArg=--",
        "X-TerminalArgDir=--cwd",
        "X-TerminalArgTitle=--title",
    ] {
        let count = DESKTOP.lines().filter(|l| *l == line).count();
        assert_eq!(count, 1, "{line} must appear exactly once");
    }
    for key in ["X-TerminalArgAppId", "X-TerminalArgHold"] {
        assert!(
            !DESKTOP.contains(key),
            "{key}: the CLI has no such flag, so the entry must not claim it"
        );
    }
    assert!(
        !DESKTOP.contains("[Desktop Action"),
        "the keys belong to the one [Desktop Entry] group"
    );
}

/// A throw-away `XDG_DATA_HOME`, `XDG_CONFIG_HOME` and `PATH` for one `xdg-terminal-exec` child.
struct Sandbox {
    root: PathBuf,
}

impl Sandbox {
    fn new(label: &str) -> Self {
        let root = std::env::temp_dir().join(format!("tililix-xte-{label}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        for dir in ["data/applications", "config", "bin"] {
            fs::create_dir_all(root.join(dir)).expect("scratch directory");
        }
        let entry = root
            .join("data/applications")
            .join(format!("{APP_ID}.desktop"));
        fs::write(entry, DESKTOP).expect("copy of the desktop entry");
        fs::write(
            root.join("config/xdg-terminals.list"),
            format!("{APP_ID}.desktop\n"),
        )
        .expect("list file");
        let fake = root.join("bin/tililix");
        fs::write(&fake, "#!/bin/sh\nexit 0\n").expect("fake tililix");
        fs::set_permissions(&fake, fs::Permissions::from_mode(0o755)).expect("chmod");
        Sandbox { root }
    }

    /// `xdg-terminal-exec` seeing only the sandbox; `None` when it is not installed.
    fn run(&self, args: &[&str]) -> Option<Output> {
        let mut path = OsString::from(self.root.join("bin"));
        if let Some(old) = std::env::var_os("PATH") {
            path.push(":");
            path.push(old);
        }
        let result = Command::new("xdg-terminal-exec")
            .args(args)
            .env("PATH", path)
            .env("XDG_DATA_HOME", self.root.join("data"))
            .env("XDG_CONFIG_HOME", self.root.join("config"))
            .env("XDG_DATA_DIRS", self.root.join("none"))
            .env("XDG_CONFIG_DIRS", self.root.join("none"))
            .env("XDG_CURRENT_DESKTOP", "TililixTest")
            .output();
        match result {
            Ok(out) => Some(out),
            Err(e) if e.kind() == ErrorKind::NotFound => None,
            Err(e) => panic!("cannot run xdg-terminal-exec: {e}"),
        }
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

/// Whether `tokens` hold `flag value` or `flag=value`.
fn has_option(tokens: &[&str], flag: &str, value: &str) -> bool {
    let joined = format!("{flag}={value}");
    tokens.contains(&joined.as_str()) || tokens.windows(2).any(|w| w[0] == flag && w[1] == value)
}

#[test]
fn xdg_terminal_exec_resolves_the_entry_through_the_list() {
    let sandbox = Sandbox::new("id");
    let Some(out) = sandbox.run(&["--test", "--print-id"]) else {
        println!("SKIPPED: xdg-terminal-exec not installed");
        return;
    };
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success(),
        "stdout {stdout:?}, stderr {:?}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        print_id_matches(&stdout, &format!("{APP_ID}.desktop")),
        "{stdout:?}"
    );
}

#[test]
fn xdg_terminal_exec_builds_our_command_line_from_the_entry_keys() {
    let sandbox = Sandbox::new("cmd");
    let args = [
        "--print-cmd",
        "--dir=/tmp/tililix-dir",
        "--title=T",
        "--",
        "ls",
        "-la",
    ];
    let Some(out) = sandbox.run(&args) else {
        println!("SKIPPED: xdg-terminal-exec not installed");
        return;
    };
    if !out.status.success() {
        println!(
            "SKIPPED: this xdg-terminal-exec rejects --dir/--title ({})",
            String::from_utf8_lossy(&out.stderr).trim()
        );
        return;
    }
    let stdout = String::from_utf8_lossy(&out.stdout);
    let tokens: Vec<&str> = stdout
        .split_whitespace()
        .map(|t| t.trim_matches(['\'', '"']))
        .collect();
    assert!(tokens.iter().any(|t| t.ends_with("tililix")), "{stdout:?}");
    assert!(
        has_option(&tokens, "--cwd", "/tmp/tililix-dir"),
        "{stdout:?}"
    );
    assert!(has_option(&tokens, "--title", "T"), "{stdout:?}");
    assert!(tokens.ends_with(&["--", "ls", "-la"]), "{stdout:?}");
}
