//! The environment a pane on the real agent gets, with a stand-in `flatpak-spawn`
//! that gives the agent a controlled "host" environment and a fake `systemctl`.

use std::io::Read;
use std::os::unix::fs::PermissionsExt;
use std::sync::Arc;
use std::time::{Duration, Instant};

use tililix_pty::agent_start::{AgentLauncher, Launcher};
use tililix_pty::client::AgentClient;
use tililix_pty::wire::{EnvSpec, LaunchKind, LaunchSpec, Message, Size, SpawnRequest};

const LONG: Duration = Duration::from_secs(10);

fn script(path: &std::path::Path, body: &str) {
    std::fs::write(path, format!("#!/bin/sh\n{body}\n")).expect("write");
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).expect("chmod");
}

/// An agent whose environment is only what a host session would hold, plus a
/// `systemctl` answering with a session variable and one that needs `$'…'`.
fn start(name: &str) -> (Arc<AgentClient>, std::path::PathBuf) {
    let dir = std::env::temp_dir().join(format!("tililix-env-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let bin = dir.join("bin");
    std::fs::create_dir_all(&bin).expect("scratch");
    script(
        &bin.join("systemctl"),
        "case \"$*\" in\n  '--user show-environment') printf 'FROM_SYSTEMD=ok\\nMULTI=$'\"'\"'a\\\\nb'\"'\"'\\nGHOSTTY_FROM_SYSTEMD=1\\n';;\n  *) exit 1;;\nesac",
    );
    let agent = dir.join("tililix-agent");
    std::fs::copy(env!("CARGO_BIN_EXE_tililix-agent"), &agent).expect("copy the agent");
    let spawn = dir.join("flatpak-spawn");
    script(
        &spawn,
        &format!(
            "while [ $# -gt 0 ]; do case \"$1\" in --host|--watch-bus|--forward-fd=*) shift ;; *) break ;; esac; done\nexec env -i PATH='{}:/usr/bin:/bin' HOME=/tmp USER=nobody HOST_ONLY=1 GHOSTTY_RESOURCES_DIR=/g TILILIX_PANE=99 \"$@\"",
            bin.display()
        ),
    );
    let launcher = AgentLauncher::new(spawn.into_os_string(), agent);
    let stream = launcher.launch().expect("launch");
    (AgentClient::connect(stream, LONG).expect("handshake"), dir)
}

fn request(overlay: tililix_pty::wire::EnvSpec) -> SpawnRequest {
    SpawnRequest {
        launch: LaunchSpec {
            kind: LaunchKind::Command {
                argv: vec![
                    "/bin/sh".into(),
                    "-c".into(),
                    "env; echo MULTI_LEN=${#MULTI}; echo END_MARK".into(),
                ],
            },
            cwds: vec!["/".into()],
            strict: true,
        },
        env: overlay,
        size: Size {
            cols: 80,
            rows: 24,
            x_pixels: 0,
            y_pixels: 0,
        },
    }
}

/// What the Tililix UI sends for pane 3 (the overlay of `agent_overlay(Some(3), true)`, written out
/// so this test crate needs no dependency on `tililix-core`).
fn overlay() -> EnvSpec {
    EnvSpec {
        auto_term: true,
        set: [
            ("COLORTERM", "truecolor"),
            ("TERM_PROGRAM", "tililix"),
            ("TERM_PROGRAM_VERSION", "test"),
            ("TERM_FEATURES", "T3CwLrMSc3UTs2BFGsSyHNoP"),
            ("TILILIX_PANE", "3"),
        ]
        .map(|(k, v)| (k.into(), v.into()))
        .to_vec(),
        unset: vec!["TILILIX_PANE".into()],
        unset_prefixes: vec!["GHOSTTY_".into(), "ALACRITTY_".into()],
    }
}

fn output_of(client: &Arc<AgentClient>, env: EnvSpec) -> String {
    let process = client.spawn(request(env), LONG).expect("spawn");
    let mut master = std::fs::File::from(process.master().try_clone().expect("dup"));
    let deadline = Instant::now() + LONG;
    let mut out = Vec::new();
    let mut buf = [0u8; 4096];
    while !String::from_utf8_lossy(&out).contains("END_MARK\r") {
        assert!(
            Instant::now() < deadline,
            "no end mark: {}",
            String::from_utf8_lossy(&out)
        );
        match master.read(&mut buf) {
            Ok(n) if n > 0 => out.extend_from_slice(&buf[..n]),
            _ => std::thread::sleep(Duration::from_millis(5)),
        }
    }
    String::from_utf8_lossy(&out).replace('\r', "")
}

#[test]
fn a_pane_gets_the_host_environment_and_the_tililix_overlay() {
    let (client, dir) = start("overlay");
    let env = output_of(&client, overlay());
    let has = |line: &str| env.lines().any(|l| l == line);
    assert!(
        has("HOST_ONLY=1"),
        "the agent's own environment reaches the child:\n{env}"
    );
    assert!(
        has("FROM_SYSTEMD=ok"),
        "the systemd user environment reaches the child:\n{env}"
    );
    // The shell's `env` may re-quote a multi-line value, so the decoded length is checked instead.
    assert!(has("MULTI_LEN=3"), "a `$'…'` value was decoded:\n{env}");
    assert!(has("COLORTERM=truecolor") && has("TERM_PROGRAM=tililix"));
    assert!(
        has("TILILIX_PANE=3"),
        "the host's stale pane number is replaced:\n{env}"
    );
    assert!(
        !env.lines().any(|l| l.starts_with("GHOSTTY_")),
        "foreign terminal variables are stripped:\n{env}"
    );
    assert!(
        !env.lines()
            .any(|l| l.starts_with("CARGO_") || l.starts_with("RUST")),
        "the sandbox's (here: the test's) environment never reaches the child:\n{env}"
    );
    assert!(
        !env.lines().any(|l| l.starts_with("TERMINFO")),
        "TERMINFO is never set:\n{env}"
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn term_is_chosen_on_the_host() {
    let (client, dir) = start("term");
    let env = output_of(&client, overlay());
    let term = env
        .lines()
        .find_map(|l| l.strip_prefix("TERM="))
        .expect("a TERM");
    assert!(
        term == "xterm-tililix-256color" || term == "xterm-256color",
        "TERM={term}"
    );
    // A UI that tries to steer it is overridden, and TERMINFO is refused outright.
    let mut steered = overlay();
    steered.set.push(("TERM".into(), "dumb".into()));
    let env = output_of(&client, steered);
    assert!(!env.lines().any(|l| l == "TERM=dumb"), "{env}");
    let mut evil = overlay();
    evil.set.push(("TERMINFO".into(), "/evil".into()));
    let refused = client.spawn(request(evil), LONG);
    assert!(
        refused.is_err(),
        "a TERMINFO in the overlay must be refused"
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn the_preferred_shell_is_an_absolute_executable() {
    let (client, dir) = start("shell");
    let (reply, _) = client
        .request(Message::PreferredShell, LONG)
        .expect("answer");
    let Message::Shell { path } = reply else {
        panic!("{reply:?}")
    };
    assert!(std::path::Path::new(&path).is_absolute(), "{path:?}");
    assert!(
        std::fs::metadata(&path).is_ok_and(|m| m.permissions().mode() & 0o111 != 0),
        "{path:?}"
    );
    std::fs::remove_dir_all(&dir).ok();
}
