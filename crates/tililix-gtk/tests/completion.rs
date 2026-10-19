//! Shell completion end to end: the built binary answers `COMPLETE=<shell>`
//! requests the way the registration scripts make them. No display and no
//! running instance are needed; each run gets an empty config directory and
//! a session bus address that does not exist.

use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

const BIN: &str = env!("CARGO_BIN_EXE_tililix");

/// A scratch directory, removed with everything in it when dropped, so a
/// failing test cleans up too.
struct Scratch(PathBuf);

impl std::ops::Deref for Scratch {
    type Target = Path;

    fn deref(&self) -> &Path {
        &self.0
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A fresh directory under the system temp dir, unique to this test.
fn scratch(name: &str) -> Scratch {
    let dir =
        std::env::temp_dir().join(format!("tililix-completion-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create scratch dir");
    Scratch(dir)
}

/// `tililix` with an isolated environment: its own config dir, no pane, and
/// no reachable session bus (so no developer instance can answer).
fn tililix(config: &Path) -> Command {
    let mut cmd = Command::new(BIN);
    cmd.env("XDG_CONFIG_HOME", config)
        .env(
            "DBUS_SESSION_BUS_ADDRESS",
            "unix:path=/nonexistent/tililix-test",
        )
        .env_remove("TILILIX_PANE")
        .env_remove("COMPLETE");
    cmd
}

/// Runs a fish-style request (the cursor is on the last word) and returns
/// the candidates, without their descriptions.
fn fish(config: &Path, words: &[&str]) -> Vec<String> {
    let out = tililix(config)
        .env("COMPLETE", "fish")
        .arg("--")
        .arg("tililix")
        .args(words)
        .output()
        .expect("run tililix");
    assert!(out.status.success(), "{words:?}: {out:?}");
    assert!(out.stderr.is_empty(), "{words:?}: stderr {out:?}");
    String::from_utf8(out.stdout)
        .expect("UTF-8")
        .lines()
        .map(|line| line.split('\t').next().unwrap_or_default().to_owned())
        .collect()
}

/// The registration script `COMPLETE=<shell> tililix` prints.
fn complete_env_script(shell: &str) -> Output {
    let scratch = scratch(&format!("env-{shell}"));
    tililix(&scratch)
        .env("COMPLETE", shell)
        .output()
        .expect("run tililix")
}

#[test]
fn completions_prints_the_script_complete_env_registers() {
    let scratch = scratch("verb");
    for (shell, anchor) in [
        ("bash", "-F _clap_complete_tililix tililix"),
        ("zsh", "compdef _clap_dynamic_completer_tililix tililix"),
        ("fish", "--command tililix"),
    ] {
        let verb = tililix(&scratch)
            .args(["completions", shell])
            .output()
            .expect("run tililix");
        assert!(verb.status.success(), "{shell}: {verb:?}");
        assert!(verb.stderr.is_empty(), "{shell}: {verb:?}");
        let script = String::from_utf8(verb.stdout.clone()).expect("UTF-8");
        assert!(script.contains(anchor), "{shell}: {script}");
        // The callback runs `tililix` from PATH, never the build directory.
        assert!(!script.contains("target/"), "{shell}: {script}");
        let env = complete_env_script(shell);
        assert!(env.status.success(), "{shell}: {env:?}");
        assert_eq!(verb.stdout, env.stdout, "{shell}");
    }
}

/// Whether `shell` is installed.
fn installed(shell: &str) -> bool {
    Command::new(shell)
        .arg("-c")
        .arg("exit 0")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

#[test]
fn every_script_passes_its_shells_syntax_check() {
    let scratch = scratch("syntax");
    for shell in ["bash", "zsh", "fish"] {
        if !installed(shell) {
            eprintln!("skipped: {shell} is not installed");
            continue;
        }
        let script = tililix(&scratch)
            .args(["completions", shell])
            .output()
            .expect("run tililix")
            .stdout;
        let mut check = Command::new(shell)
            .arg("-n")
            .stdin(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("run the shell");
        check
            .stdin
            .take()
            .expect("stdin")
            .write_all(&script)
            .expect("write the script");
        let out = check.wait_with_output().expect("wait for the shell");
        assert!(out.status.success(), "{shell} -n: {out:?}");
    }
}

#[test]
fn verbs_and_their_values_complete() {
    let config = scratch("verbs");
    assert_eq!(fish(&config, &["spl"]), ["split"]);
    let split = fish(&config, &["split", ""]);
    assert_eq!(split[..2], ["right", "down"]);
    assert!(split.contains(&"--pane".to_owned()), "{split:?}");
    assert_eq!(fish(&config, &["close", "w"]), ["window"]);
    assert_eq!(fish(&config, &["completions", "z"]), ["zsh"]);
    assert_eq!(fish(&config, &["list", "pr"]), ["profiles"]);
}

#[test]
fn flags_a_verb_does_not_use_are_never_offered() {
    let config = scratch("hidden");
    assert!(fish(&config, &["maximize", "--c"]).is_empty());
    assert_eq!(fish(&config, &["split", "--t"]), Vec::<String>::new());
    let completions = fish(&config, &["completions", "--"]);
    assert_eq!(completions, ["--help"]);
}

#[test]
fn profile_lists_the_configured_profiles() {
    let config = scratch("profiles");
    std::fs::create_dir_all(config.join("tililix")).expect("mkdir");
    std::fs::write(
        config.join("tililix/config.toml"),
        "default_profile = \"work\"\n[profiles.work]\n[profiles.ops]\n",
    )
    .expect("write config");
    let profiles = fish(&config, &["tab", "--profile", ""]);
    assert!(
        profiles.contains(&"work".to_owned()) && profiles.contains(&"ops".to_owned()),
        "{profiles:?}"
    );
    assert_eq!(fish(&config, &["--profile", "o"]), ["ops"]);
}

#[test]
fn a_broken_config_still_completes_quietly() {
    let config = scratch("broken");
    std::fs::create_dir_all(config.join("tililix")).expect("mkdir");
    std::fs::write(config.join("tililix/config.toml"), "[profiles.\n").expect("write");
    // `fish` asserts success and an empty stderr.
    fish(&config, &["tab", "--profile", ""]);
}

#[test]
fn pane_without_an_instance_offers_only_focused_and_stays_fast() {
    let config = scratch("pane");
    let start = Instant::now();
    assert_eq!(fish(&config, &["maximize", "--pane", ""]), ["focused"]);
    assert!(
        start.elapsed() < Duration::from_secs(2),
        "{:?}",
        start.elapsed()
    );
    assert_eq!(fish(&config, &["--pane", "f"]), ["focused"]);
}

/// A directory holding an executable `tililix-fake-cmd` and a plain `notes.txt`.
fn fake_bin(name: &str) -> Scratch {
    let dir = scratch(name);
    let exe = dir.join("tililix-fake-cmd");
    std::fs::write(&exe, "#!/bin/sh\n").expect("write");
    std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    std::fs::write(dir.join("notes.txt"), "").expect("write");
    dir
}

/// A fish-style request with `PATH` and the working directory set to `dir`.
fn fish_in(dir: &Path, words: &[&str]) -> Vec<String> {
    let out = tililix(dir)
        .env("COMPLETE", "fish")
        .env("PATH", dir)
        .current_dir(dir)
        .arg("--")
        .arg("tililix")
        .args(words)
        .output()
        .expect("run tililix");
    assert!(out.status.success() && out.stderr.is_empty(), "{out:?}");
    String::from_utf8(out.stdout)
        .expect("UTF-8")
        .lines()
        .map(|line| line.split('\t').next().unwrap_or_default().to_owned())
        .collect()
}

#[test]
fn the_program_after_e_or_double_dash_completes_as_a_command_line() {
    let dir = fake_bin("exec");
    for words in [
        &["-e", "tililix-f"][..],
        &["split", "right", "--", "tililix-f"],
        &["tab", "--title", "-e", "-e", ""],
    ] {
        assert_eq!(fish_in(&dir, words), ["tililix-fake-cmd"], "{words:?}");
    }
    // Later words are paths, never tililix's own verbs or flags.
    let args = fish_in(&dir, &["-e", "tililix-fake-cmd", ""]);
    assert!(args.contains(&"notes.txt".to_owned()), "{args:?}");
    assert!(
        !args.iter().any(|a| a == "split" || a.starts_with("--")),
        "{args:?}"
    );
    assert!(fish_in(&dir, &["-e", "vim", "--p"]).is_empty());
    // `-e` as a flag's value does not start the command.
    assert!(fish_in(&dir, &["--title", "-e", "sp"]).contains(&"split".to_owned()));
}

#[test]
fn bash_completes_the_word_at_its_index_not_the_last_one() {
    let dir = fake_bin("bash-index");
    let request = |index: &str, words: &[&str]| {
        let out = tililix(&dir)
            .env("COMPLETE", "bash")
            .env("_CLAP_COMPLETE_INDEX", index)
            .env("_CLAP_IFS", "\n")
            .env("PATH", &*dir)
            .arg("--")
            .arg("tililix")
            .args(words)
            .output()
            .expect("run tililix");
        assert!(out.status.success() && out.stderr.is_empty(), "{out:?}");
        String::from_utf8(out.stdout).expect("UTF-8")
    };
    assert_eq!(request("1", &["spl", "-e", "vim"]), "split");
    assert_eq!(request("2", &["-e", "tililix-f", "x"]), "tililix-fake-cmd");
}

#[test]
fn completions_rejects_an_unknown_shell_with_a_suggestion() {
    let out = tililix(&scratch("bad-shell"))
        .args(["completions", "zhs"])
        .env("NO_COLOR", "1")
        .output()
        .expect("run tililix");
    assert_eq!(out.status.code(), Some(2));
    assert!(out.stdout.is_empty());
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("tip: a similar shell exists: 'zsh'"),
        "{stderr}"
    );
}
