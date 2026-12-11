//! A pane on the real agent: spawn, I/O, cached queries, exit, agent death.

use std::io::{Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use tililix_pty::agent_start::{AgentLauncher, Launcher};
use tililix_pty::client::AgentClient;
use tililix_pty::wire::{EnvSpec, LaunchKind, LaunchSpec, Size, SpawnRequest};
use tililix_pty::PtyProcess;

const LONG: Duration = Duration::from_secs(10);

fn start() -> (Arc<AgentClient>, std::path::PathBuf) {
    let dir = std::env::temp_dir().join(format!(
        "tililix-client-{}-{}",
        std::process::id(),
        std::thread::current().name().unwrap_or("t")
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("scratch");
    let script = dir.join("flatpak-spawn");
    std::fs::write(&script, "#!/bin/sh\nwhile [ $# -gt 0 ]; do case \"$1\" in --host|--watch-bus|--forward-fd=*) shift ;; *) break ;; esac; done\nexec \"$@\"\n").expect("write");
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    // A private copy of the agent: its unique path lets one test kill its own agent only.
    let agent = dir.join("tililix-agent");
    std::fs::copy(env!("CARGO_BIN_EXE_tililix-agent"), &agent).expect("copy the agent");
    let launcher = AgentLauncher::new(script.into_os_string(), agent);
    let stream = launcher.launch().expect("launch");
    (AgentClient::connect(stream, LONG).expect("handshake"), dir)
}

fn shell(cwd: &str) -> SpawnRequest {
    SpawnRequest {
        launch: LaunchSpec {
            kind: LaunchKind::Command {
                argv: vec!["/bin/sh".into()],
            },
            cwds: vec![cwd.into()],
            strict: true,
        },
        env: EnvSpec {
            auto_term: true,
            ..EnvSpec::default()
        },
        size: Size {
            cols: 80,
            rows: 24,
            x_pixels: 0,
            y_pixels: 0,
        },
    }
}

fn read_until(master: &mut std::fs::File, needle: &str) -> String {
    let deadline = Instant::now() + LONG;
    let mut out = Vec::new();
    let mut buf = [0u8; 4096];
    while !String::from_utf8_lossy(&out).contains(needle) {
        match master.read(&mut buf) {
            Ok(0) | Err(_) if Instant::now() >= deadline => panic!("never saw {needle:?}"),
            Ok(n) if n > 0 => out.extend_from_slice(&buf[..n]),
            _ => std::thread::sleep(Duration::from_millis(5)),
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[test]
fn a_pane_on_the_agent_runs_a_shell_and_reports_its_directory() {
    let (client, dir) = start();
    let process = PtyProcess::Agent(client.spawn(shell("/"), LONG).expect("spawn"));
    let mut master = std::fs::File::from(process.master().try_clone().expect("dup"));
    master
        .write_all(b"cd /tmp && echo MARK_$((6*7))\n")
        .expect("type");
    read_until(&mut master, "MARK_42");
    let deadline = Instant::now() + LONG;
    while process.cwd().as_deref() != Some(std::path::Path::new("/tmp")) {
        assert!(Instant::now() < deadline, "cwd stayed {:?}", process.cwd());
        std::thread::sleep(Duration::from_millis(20));
    }
    process
        .resize(120, 40, 0, 0)
        .expect("resize through the passed master");
    master.write_all(b"stty size\n").expect("type");
    read_until(&mut master, "40 120");
    drop(process);
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn a_foreground_program_is_named_and_the_info_handler_fires() {
    let (client, dir) = start();
    let process = PtyProcess::Agent(client.spawn(shell("/"), LONG).expect("spawn"));
    let changed = Arc::new(AtomicUsize::new(0));
    let counted = changed.clone();
    process.set_info_handler(Arc::new(move || {
        counted.fetch_add(1, Ordering::SeqCst);
    }));
    let mut master = std::fs::File::from(process.master().try_clone().expect("dup"));
    master.write_all(b"sleep 30\n").expect("type");
    let deadline = Instant::now() + LONG;
    loop {
        if process.foreground_job().and_then(|j| j.name).as_deref() == Some("sleep") {
            break;
        }
        assert!(Instant::now() < deadline, "no foreground job seen");
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(
        changed.load(Ordering::SeqCst) >= 1,
        "the info handler never fired"
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn a_dying_agent_runs_the_lost_handler_of_each_pane() {
    let (client, dir) = start();
    let process = PtyProcess::Agent(client.spawn(shell("/"), LONG).expect("spawn"));
    let lost = Arc::new(AtomicUsize::new(0));
    let counted = lost.clone();
    process.set_lost_handler(Arc::new(move || {
        counted.fetch_add(1, Ordering::SeqCst);
    }));
    // The agent has no process handle here: kill it by its private path.
    let out = std::process::Command::new("pkill")
        .args([
            "-KILL",
            "-f",
            &format!("{}/tililix-agent --socket-fd=3", dir.display()),
        ])
        .status()
        .expect("pkill");
    assert!(out.success(), "no agent process to kill");
    let deadline = Instant::now() + LONG;
    while lost.load(Ordering::SeqCst) == 0 {
        assert!(Instant::now() < deadline, "the lost handler never ran");
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(!client.is_alive());
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn dropping_a_pane_hangs_its_shell_up() {
    let (client, dir) = start();
    let process = PtyProcess::Agent(client.spawn(shell("/"), LONG).expect("spawn"));
    let mut master = std::fs::File::from(process.master().try_clone().expect("dup"));
    master.write_all(b"echo PID=$$.; sleep 60\n").expect("type");
    let out = read_until(&mut master, ".\r");
    let pid: i32 = out
        .rsplit("PID=")
        .next()
        .and_then(|s| s.split('.').next())
        .and_then(|s| s.parse().ok())
        .expect("a pid");
    drop(process);
    drop(master);
    let deadline = Instant::now() + LONG;
    while std::path::Path::new(&format!("/proc/{pid}")).exists()
        && std::fs::read_to_string(format!("/proc/{pid}/stat")).is_ok_and(|s| !s.contains(") Z"))
    {
        assert!(Instant::now() < deadline, "the shell outlived its pane");
        std::thread::sleep(Duration::from_millis(10));
    }
    std::fs::remove_dir_all(&dir).ok();
}
