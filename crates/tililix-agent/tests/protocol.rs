//! The agent end to end: handshake, spawn, I/O through the passed master,
//! queries, exits, signals, hang-up on disconnect.

mod common;

use common::*;
use std::ffi::OsString;
use tililix_pty::wire::{ErrorCode, Message};

#[test]
fn the_version_flag_reports_the_protocol() {
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_tililix-agent"))
        .arg("--version")
        .output()
        .expect("run");
    let text = String::from_utf8(out.stdout).expect("utf-8");
    assert!(text.starts_with("tililix-agent "), "{text}");
    assert!(text.trim_end().ends_with("(protocol 1)"), "{text}");
    assert!(out.status.success());
}

#[test]
fn a_bad_argument_exits_2_without_serving() {
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_tililix-agent"))
        .arg("--socket-fd=1")
        .output()
        .expect("run");
    assert_eq!(out.status.code(), Some(2));
}

#[test]
fn a_descriptor_that_is_not_a_socket_exits_2() {
    let out = std::process::Command::new("sh")
        .arg("-c")
        .arg("exec \"$0\" --socket-fd=3 3</dev/null")
        .arg(env!("CARGO_BIN_EXE_tililix-agent"))
        .output()
        .expect("run");
    assert_eq!(out.status.code(), Some(2));
}

#[test]
fn another_protocol_version_gets_an_error_and_the_agent_exits() {
    let mut agent = Agent::start();
    let (reply, _) = agent.request(Message::Hello { version: 999 });
    assert!(
        matches!(
            reply,
            Message::Error {
                code: ErrorCode::Version,
                ..
            }
        ),
        "{reply:?}"
    );
    assert!(agent.wait_exit().success());
}

#[test]
fn a_spawned_shell_answers_through_the_passed_master() {
    let mut agent = Agent::ready();
    let (_pane, mut master) = agent.spawn_command(&["/bin/sh"]);
    type_into(&mut master, "printf 'UNIQUE_%s\\n' 42\n");
    let out = read_until(&mut master, "UNIQUE_42");
    assert!(out.contains("UNIQUE_42"), "{out:?}");
}

#[test]
fn the_child_gets_the_requested_environment_and_no_blocked_signals() {
    let mut agent = Agent::ready();
    let mut req = command_request(&["/bin/sh", "-c", "echo T=$TERM; echo P=$TILILIX_PANE; echo U=${TMUX-unset}; grep SigBlk /proc/self/status; echo DONE"], "/");
    req.env.auto_term = true;
    req.env.set = vec![(OsString::from("TILILIX_PANE"), OsString::from("7"))];
    req.env.unset = vec![OsString::from("TMUX")];
    let (reply, fds) = agent.request(Message::Spawn(req));
    let Message::SpawnOk(reply) = reply else {
        panic!("{reply:?}")
    };
    assert!(matches!(
        reply.term.as_deref(),
        Some("xterm-tililix-256color" | "xterm-256color")
    ));
    let mut master = std::fs::File::from(tililix_pty::wire::take_master(fds).expect("master"));
    let out = read_until(&mut master, "DONE");
    assert!(
        out.contains(&format!("T={}", reply.term.expect("term"))),
        "{out:?}"
    );
    assert!(out.contains("P=7"), "{out:?}");
    assert!(out.contains("U=unset"), "{out:?}");
    assert!(out.contains("SigBlk:\t0000000000000000"), "{out:?}");
}

#[test]
fn the_cwd_and_the_foreground_job_are_visible_from_the_host() {
    let mut agent = Agent::ready();
    let (pane, mut master) = agent.spawn_command(&["/bin/sh"]);
    type_into(&mut master, "cd /tmp && exec sleep 30\n");
    let deadline = std::time::Instant::now() + TIMEOUT;
    loop {
        let (reply, _) = agent.request(Message::Query { pane });
        let Message::QueryOk(info) = reply else {
            panic!("{reply:?}")
        };
        // `exec` replaced the shell: the child itself is `sleep`, in /tmp, holding the foreground.
        if info.child_name.as_deref() == Some("sleep")
            && info.cwd.as_deref() == Some(std::ffi::OsStr::new("/tmp"))
        {
            break;
        }
        assert!(std::time::Instant::now() < deadline, "stayed {info:?}");
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
}

#[test]
fn a_job_in_the_foreground_is_named() {
    let mut agent = Agent::ready();
    let (pane, mut master) = agent.spawn_command(&["/bin/sh", "-i"]);
    type_into(&mut master, "sleep 30\n");
    let deadline = std::time::Instant::now() + TIMEOUT;
    loop {
        let (reply, _) = agent.request(Message::Query { pane });
        let Message::QueryOk(info) = reply else {
            panic!("{reply:?}")
        };
        if info.foreground.as_ref().and_then(|j| j.name.as_deref()) == Some("sleep") {
            break;
        }
        assert!(std::time::Instant::now() < deadline, "stayed {info:?}");
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
}

#[test]
fn an_exit_is_reported_as_an_event_with_the_wait_status() {
    let mut agent = Agent::ready();
    let (pane, _master) = agent.spawn_command(&["/bin/sh", "-c", "exit 7"]);
    let status = agent.wait_exited(pane);
    assert_eq!(libc::WEXITSTATUS(status), 7);
    let (reply, _) = agent.request(Message::Query { pane });
    assert!(matches!(
        reply,
        Message::Error {
            code: ErrorCode::UnknownPane,
            ..
        }
    ));
}

#[test]
fn close_hangs_the_child_up_and_signal_terminates_it() {
    let mut agent = Agent::ready();
    let (pane, mut master) = agent.spawn_command(&["/bin/sh", "-c", "echo PID=$$.; exec sleep 60"]);
    let pid = read_pid(&mut master);
    let (reply, _) = agent.request(Message::Signal {
        pane,
        signo: libc::SIGTERM,
    });
    assert_eq!(reply, Message::Ack);
    assert_eq!(libc::WTERMSIG(agent.wait_exited(pane)), libc::SIGTERM);

    let (pane2, mut master2) =
        agent.spawn_command(&["/bin/sh", "-c", "echo PID=$$.; exec sleep 60"]);
    let pid2 = read_pid(&mut master2);
    let (reply, _) = agent.request(Message::Close { pane: pane2 });
    assert_eq!(reply, Message::Ack);
    let deadline = std::time::Instant::now() + TIMEOUT;
    while pid_alive(pid2) {
        assert!(
            std::time::Instant::now() < deadline,
            "pane 2's child outlived Close"
        );
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert!(!pid_alive(pid), "pane 1's child is gone");
}

#[test]
fn the_client_leaving_hangs_every_child_up_and_the_agent_exits() {
    let mut agent = Agent::ready();
    let (_, mut master) = agent.spawn_command(&["/bin/sh", "-c", "echo PID=$$.; exec sleep 60"]);
    let pid = read_pid(&mut master);
    agent
        .sock
        .shutdown(std::net::Shutdown::Both)
        .expect("shutdown");
    assert!(agent.wait_exit().success(), "EOF is an orderly end");
    let deadline = std::time::Instant::now() + TIMEOUT;
    while pid_alive(pid) {
        assert!(
            std::time::Instant::now() < deadline,
            "the child outlived the agent"
        );
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
}

#[test]
fn sigterm_hangs_the_children_up_too() {
    let mut agent = Agent::ready();
    let (_, mut master) = agent.spawn_command(&["/bin/sh", "-c", "echo PID=$$.; exec sleep 60"]);
    let pid = read_pid(&mut master);
    std::process::Command::new("kill")
        .arg("-TERM")
        .arg(agent.pid().to_string())
        .status()
        .expect("kill");
    assert!(agent.wait_exit().success());
    let deadline = std::time::Instant::now() + TIMEOUT;
    while pid_alive(pid) {
        assert!(
            std::time::Instant::now() < deadline,
            "the child outlived the agent"
        );
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
}

#[test]
fn the_host_answers_path_and_shell_questions() {
    let mut agent = Agent::ready();
    let (reply, _) = agent.request(Message::PreferredShell);
    let Message::Shell { path } = reply else {
        panic!("{reply:?}")
    };
    assert!(std::path::Path::new(&path).is_absolute());
    let (reply, _) = agent.request(Message::CheckDir {
        path: OsString::from("/tmp"),
    });
    assert_eq!(
        reply,
        Message::Resolved {
            path: Some(OsString::from("/tmp"))
        }
    );
    let (reply, _) = agent.request(Message::Resolve {
        program: OsString::from("sh"),
        cwd: OsString::from("/"),
    });
    assert!(matches!(reply, Message::Resolved { path: Some(_) }));
}
