//! Hostile and broken peers: the agent must fail safe on every one.

mod common;

use common::*;
use std::ffi::OsString;
use std::io::Write;
use std::os::fd::AsFd;
use std::os::unix::ffi::OsStringExt;
use tililix_pty::frame::write_frame;
use tililix_pty::wire::{self, ErrorCode, Message};

fn is_error(message: &Message, code: ErrorCode) -> bool {
    matches!(message, Message::Error { code: c, .. } if *c == code)
}

/// The agent exits (not hangs) after a violation that cannot be resynchronised,
/// and the child it was serving is hung up.
fn assert_agent_ends_and_hangs_up(mut agent: Agent, pid: i32) {
    let status = agent.wait_exit();
    assert_eq!(
        status.code(),
        Some(1),
        "a violation is a failed exit, not a crash"
    );
    let deadline = std::time::Instant::now() + TIMEOUT;
    while pid_alive(pid) {
        assert!(std::time::Instant::now() < deadline, "the child survived");
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
}

fn spawn_sleeper(agent: &mut Agent) -> i32 {
    let (_, mut master) = agent.spawn_command(&["/bin/sh", "-c", "echo PID=$$.; exec sleep 60"]);
    read_pid(&mut master)
}

#[test]
fn an_oversized_length_header_ends_the_agent_without_allocating() {
    let mut agent = Agent::ready();
    let pid = spawn_sleeper(&mut agent);
    agent
        .sock
        .write_all(&u32::MAX.to_le_bytes())
        .expect("header");
    assert_agent_ends_and_hangs_up(agent, pid);
}

#[test]
fn a_frame_cut_short_by_a_closing_peer_ends_the_agent() {
    let mut agent = Agent::ready();
    let pid = spawn_sleeper(&mut agent);
    agent.sock.write_all(&100u32.to_le_bytes()).expect("header");
    agent
        .sock
        .write_all(b"only a little")
        .expect("part of the payload");
    agent
        .sock
        .shutdown(std::net::Shutdown::Write)
        .expect("shutdown");
    assert_agent_ends_and_hangs_up(agent, pid);
}

#[test]
fn a_half_header_then_silence_times_out_instead_of_hanging() {
    let mut agent = Agent::ready();
    let pid = spawn_sleeper(&mut agent);
    agent.sock.write_all(&[1, 0]).expect("half a header");
    assert_agent_ends_and_hangs_up(agent, pid);
}

#[test]
fn a_garbage_payload_is_answered_and_the_connection_survives() {
    let mut agent = Agent::ready();
    write_frame(&agent.sock, &[250, 9, 0, 0, 0, 1, 2, 3], &[]).expect("unknown kind");
    let (id, reply, _) = agent.recv();
    assert_eq!(id, 9, "the refusal is addressed to the request id");
    assert!(is_error(&reply, ErrorCode::Malformed), "{reply:?}");
    write_frame(&agent.sock, &[], &[]).expect("an empty payload");
    let (_, reply, _) = agent.recv();
    assert!(is_error(&reply, ErrorCode::Malformed), "{reply:?}");
    let (reply, _) = agent.request(Message::PreferredShell);
    assert!(
        matches!(reply, Message::Shell { .. }),
        "still serving: {reply:?}"
    );
}

#[test]
fn requests_before_the_handshake_are_refused() {
    let mut agent = Agent::start();
    let (reply, _) = agent.request(Message::PreferredShell);
    assert!(is_error(&reply, ErrorCode::NotHandshaken), "{reply:?}");
    let (reply, _) = agent.request(Message::Spawn(command_request(&["/bin/sh"], "/")));
    assert!(is_error(&reply, ErrorCode::NotHandshaken), "{reply:?}");
}

#[test]
fn descriptors_attached_to_a_request_are_refused_and_closed() {
    let mut agent = Agent::ready();
    let baseline = agent.fd_count();
    let (reader, writer) = std::io::pipe().expect("pipe");
    for _ in 0..20 {
        let id = 77;
        write_frame(
            &agent.sock,
            &wire::encode(id, &Message::PreferredShell),
            &[writer.as_fd(), reader.as_fd()],
        )
        .expect("send with two descriptors");
        let (got, reply, _) = agent.recv();
        assert_eq!(got, id);
        assert!(is_error(&reply, ErrorCode::UnexpectedFds), "{reply:?}");
    }
    assert_eq!(
        agent.fd_count(),
        baseline,
        "the agent leaked received descriptors"
    );
}

#[test]
fn more_descriptors_than_the_limit_end_the_agent() {
    let mut agent = Agent::ready();
    let pid = spawn_sleeper(&mut agent);
    let pipes: Vec<_> = (0..6).map(|_| std::io::pipe().expect("pipe")).collect();
    let fds: Vec<_> = pipes.iter().map(|(r, _)| r.as_fd()).collect();
    let payload = wire::encode(5, &Message::PreferredShell);
    let mut raw = (payload.len() as u32).to_le_bytes().to_vec();
    raw.extend_from_slice(&payload);
    send_raw(&agent, &raw, &fds);
    assert_agent_ends_and_hangs_up(agent, pid);
}

/// Sends `raw` with `fds` attached, bypassing `write_frame`'s own limit check:
/// the agent must not rely on its peer's good behaviour.
fn send_raw(agent: &Agent, raw: &[u8], fds: &[std::os::fd::BorrowedFd<'_>]) {
    tililix_pty::frame::send_unchecked_for_tests(&agent.sock, raw, fds);
}

#[test]
fn unknown_closed_and_extreme_pane_ids_are_errors_not_crashes() {
    let mut agent = Agent::ready();
    for pane in [0u64, 1, 12345, u64::MAX] {
        for request in [
            Message::Query { pane },
            Message::Close { pane },
            Message::Signal {
                pane,
                signo: libc::SIGTERM,
            },
        ] {
            let (reply, _) = agent.request(request);
            assert!(
                is_error(&reply, ErrorCode::UnknownPane),
                "{pane}: {reply:?}"
            );
        }
    }
}

#[test]
fn no_descriptor_leaks_across_many_spawns_and_closes() {
    let mut agent = Agent::ready();
    // One warm-up cycle first: lazily opened descriptors would otherwise skew the baseline.
    let (pane, master) = agent.spawn_command(&["/bin/sh", "-c", "exit 0"]);
    agent.wait_exited(pane);
    drop(master);
    let baseline = agent.fd_count();
    for round in 0..100 {
        let (pane, master) = agent.spawn_command(&["/bin/sh", "-c", "exec sleep 60"]);
        if round % 2 == 0 {
            let (reply, _) = agent.request(Message::Close { pane });
            assert_eq!(reply, Message::Ack);
        } else {
            let (reply, _) = agent.request(Message::Signal {
                pane,
                signo: libc::SIGKILL,
            });
            assert_eq!(reply, Message::Ack);
            agent.wait_exited(pane);
        }
        drop(master);
    }
    let deadline = std::time::Instant::now() + TIMEOUT;
    while agent.fd_count() != baseline {
        assert!(
            std::time::Instant::now() < deadline,
            "agent holds {} descriptors, baseline {baseline}",
            agent.fd_count()
        );
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
}

#[test]
fn spawned_children_do_not_inherit_the_socket_or_other_descriptors() {
    let mut agent = Agent::ready();
    let (_, mut master) =
        agent.spawn_command(&["/bin/sh", "-c", "ls /proc/self/fd | tr '\\n' ' '; echo END"]);
    let out = read_until(&mut master, "END");
    // 0, 1, 2 are the PTY; the `ls` itself holds one directory descriptor.
    let fds: Vec<&str> = out
        .split("END")
        .next()
        .expect("output")
        .split_whitespace()
        .collect();
    assert!(
        fds.iter().all(|fd| fd.parse::<u32>().is_ok_and(|n| n <= 3)),
        "inherited descriptors: {fds:?}"
    );
}

#[test]
fn nul_bytes_in_paths_and_arguments_are_refused_and_the_agent_keeps_serving() {
    let mut agent = Agent::ready();
    let (reply, _) = agent.request(Message::CheckDir {
        path: OsString::from_vec(b"/tmp\0/etc".to_vec()),
    });
    assert_eq!(reply, Message::Resolved { path: None });
    let mut req = command_request(&["/bin/sh"], "/");
    req.launch.cwds = vec![OsString::from_vec(b"/\0".to_vec())];
    let (reply, _) = agent.request(Message::Spawn(req));
    assert!(
        matches!(
            reply,
            Message::Error {
                code: ErrorCode::BadCwd | ErrorCode::Nul,
                ..
            }
        ),
        "{reply:?}"
    );
    let (reply, _) = agent.request(Message::Spawn(command_request(&["/bin/sh", "a\0b"], "/")));
    assert!(is_error(&reply, ErrorCode::Nul), "{reply:?}");
    let (reply, _) = agent.request(Message::Resolve {
        program: OsString::from_vec(b"s\0h".to_vec()),
        cwd: OsString::from("/"),
    });
    assert_eq!(reply, Message::Resolved { path: None });
    let (reply, _) = agent.request(Message::PreferredShell);
    assert!(matches!(reply, Message::Shell { .. }));
}

#[test]
fn non_utf8_paths_are_ordinary_bytes() {
    let mut agent = Agent::ready();
    let mut name = format!("tililix-nonutf8-{}-", std::process::id()).into_bytes();
    name.push(0xff);
    let dir = std::env::temp_dir().join(OsString::from_vec(name));
    std::fs::create_dir_all(&dir).expect("a non-UTF-8 directory name");
    let (reply, _) = agent.request(Message::CheckDir {
        path: dir.clone().into_os_string(),
    });
    std::fs::remove_dir_all(&dir).ok();
    assert_eq!(
        reply,
        Message::Resolved {
            path: Some(dir.into_os_string())
        }
    );
}

#[test]
fn over_long_values_are_refused_and_the_agent_keeps_serving() {
    let mut agent = Agent::ready();
    let (reply, _) = agent.request(Message::CheckDir {
        path: OsString::from_vec(vec![b'a'; 5000]),
    });
    assert!(is_error(&reply, ErrorCode::Malformed), "{reply:?}");
    let mut req = command_request(&["/bin/sh"], "/");
    req.env.set = vec![(OsString::from("A"), OsString::from_vec(vec![b'v'; 200_000]))];
    let (reply, _) = agent.request(Message::Spawn(req));
    assert!(is_error(&reply, ErrorCode::Malformed), "{reply:?}");
    let argv: Vec<&str> = std::iter::repeat_n("x", 5000).collect();
    let (reply, _) = agent.request(Message::Spawn(command_request(&argv, "/")));
    assert!(is_error(&reply, ErrorCode::Malformed), "{reply:?}");
    let (reply, _) = agent.request(Message::PreferredShell);
    assert!(matches!(reply, Message::Shell { .. }));
}

#[test]
fn an_error_naming_a_huge_path_still_reaches_the_client() {
    let mut agent = Agent::ready();
    let cwd = format!("/{}", "d".repeat(4089));
    let (reply, _) = agent.request(Message::Spawn(command_request(&["/bin/sh"], &cwd)));
    assert!(is_error(&reply, ErrorCode::BadCwd), "{reply:?}");
    let (reply, _) = agent.request(Message::PreferredShell);
    assert!(matches!(reply, Message::Shell { .. }));
}

#[test]
fn a_request_for_a_hostile_environment_is_refused() {
    let mut agent = Agent::ready();
    for (key, value) in [
        ("TERMINFO", "/evil"),
        ("TERMINFO_DIRS", "/evil"),
        ("A=B", "x"),
        ("", "x"),
    ] {
        let mut req = command_request(&["/bin/sh"], "/");
        req.env.set = vec![(OsString::from(key), OsString::from(value))];
        let (reply, _) = agent.request(Message::Spawn(req));
        assert!(is_error(&reply, ErrorCode::Malformed), "{key:?}: {reply:?}");
    }
    let mut req = command_request(&["/bin/sh"], "/");
    req.env.unset_prefixes = vec![OsString::new()];
    let (reply, _) = agent.request(Message::Spawn(req));
    assert!(is_error(&reply, ErrorCode::Malformed), "{reply:?}");
}

#[test]
fn signals_outside_the_allowed_set_are_refused() {
    let mut agent = Agent::ready();
    let (pane, _master) = agent.spawn_command(&["/bin/sh", "-c", "exec sleep 60"]);
    for signo in [0, libc::SIGSEGV, libc::SIGSTOP, 9999, -5] {
        let (reply, _) = agent.request(Message::Signal { pane, signo });
        assert!(is_error(&reply, ErrorCode::BadSignal), "{signo}: {reply:?}");
    }
}

#[test]
fn replies_and_events_sent_to_the_agent_are_refused() {
    let mut agent = Agent::ready();
    for message in [
        Message::Ack,
        Message::Exited { pane: 1, status: 0 },
        Message::HelloOk { version: 1 },
    ] {
        let (reply, _) = agent.request(message);
        assert!(is_error(&reply, ErrorCode::Malformed), "{reply:?}");
    }
}

#[test]
fn many_panes_at_once_are_served_and_the_agent_stays_responsive() {
    let mut agent = Agent::ready();
    let mut kept = Vec::new();
    for _ in 0..100 {
        let (_, master) = agent.spawn_command(&["/bin/sh", "-c", "exec sleep 60"]);
        kept.push(master);
    }
    let (reply, _) = agent.request(Message::PreferredShell);
    assert!(
        matches!(reply, Message::Shell { .. }),
        "the agent still serves"
    );
    // The limit itself (a refusal, not a crash) is pinned by the session's unit test.
}
