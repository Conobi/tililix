//! The real launcher and client against the real agent, with a stand-in for `flatpak-spawn`.

use std::os::unix::fs::PermissionsExt;
use std::time::Duration;

use tililix_pty::agent_start::{AgentLauncher, Launcher};
use tililix_pty::client::AgentClient;

/// A `flatpak-spawn` that drops its own options and runs the rest, keeping fd 3 as given.
fn fake_flatpak_spawn(dir: &std::path::Path, record: &std::path::Path) -> std::path::PathBuf {
    let script = dir.join("flatpak-spawn");
    std::fs::write(
        &script,
        format!(
            "#!/bin/sh\necho \"$@\" > '{}'\nwhile [ $# -gt 0 ]; do\n  case \"$1\" in\n    --host|--watch-bus|--forward-fd=*) shift ;;\n    *) break ;;\n  esac\ndone\nexec \"$@\"\n",
            record.display()
        ),
    )
    .expect("write the stand-in");
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    script
}

fn scratch(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("tililix-launcher-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("scratch dir");
    dir
}

#[test]
fn the_launcher_starts_the_agent_and_the_client_completes_the_handshake() {
    let dir = scratch("ok");
    let record = dir.join("args");
    let launcher = AgentLauncher::new(
        fake_flatpak_spawn(&dir, &record).into_os_string(),
        env!("CARGO_BIN_EXE_tililix-agent").into(),
    );
    let stream = launcher.launch().expect("start the agent");
    let client = AgentClient::connect(stream, Duration::from_secs(10)).expect("handshake");
    assert!(client.is_alive());
    let args = std::fs::read_to_string(&record).expect("recorded arguments");
    assert!(
        args.starts_with("--host --watch-bus --forward-fd=3 "),
        "{args}"
    );
    assert!(args.trim_end().ends_with("--socket-fd=3"), "{args}");
    drop(client);
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn a_missing_flatpak_spawn_is_an_error_not_a_hang() {
    let launcher = AgentLauncher::new(
        "tililix-no-such-flatpak-spawn".into(),
        env!("CARGO_BIN_EXE_tililix-agent").into(),
    );
    // `sh` starts, then `exec` fails: the socket closes at once.
    let stream = launcher.launch().expect("sh itself starts");
    assert!(AgentClient::connect(stream, Duration::from_secs(10)).is_err());
}

#[test]
fn an_agent_that_never_answers_times_out() {
    let dir = scratch("silent");
    let record = dir.join("args");
    let silent = dir.join("silent-agent");
    std::fs::write(&silent, "#!/bin/sh\nexec sleep 30\n").expect("write");
    std::fs::set_permissions(&silent, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    let launcher = AgentLauncher::new(fake_flatpak_spawn(&dir, &record).into_os_string(), silent);
    let stream = launcher.launch().expect("start");
    let started = std::time::Instant::now();
    assert!(AgentClient::connect(stream, Duration::from_millis(500)).is_err());
    assert!(started.elapsed() < Duration::from_secs(5));
    std::fs::remove_dir_all(&dir).ok();
}
