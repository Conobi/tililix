//! `TILILIX_PTY_LOG` (debug builds): typed input is appended at enqueue;
//! replies and unlogged input (a program's clipboard read answer) are not.
//! The writes run in a child copy of this test binary, because the writer
//! reads the variable once per process.
#![cfg(debug_assertions)]

use std::os::unix::fs::PermissionsExt;
use std::os::unix::io::OwnedFd;
use std::sync::Arc;

use tililix_pty::writer::{PtyWriter, WriteSignal};

/// The pipe never fills here, so nothing is ever queued.
struct NoSignal;

impl WriteSignal for NoSignal {
    fn queue_nonempty(&self) {}
}

/// Child half, started by the test below with `TILILIX_PTY_LOG` set.
#[test]
#[ignore = "child half of input_is_logged_and_replies_are_not"]
fn write_one_input_and_one_reply() {
    let (_reader, writer) = std::io::pipe().expect("pipe");
    let writer = PtyWriter::new(Arc::new(OwnedFd::from(writer)), Arc::new(NoSignal));
    writer.write_input(b"typed").expect("input");
    writer.write_reply(b"\x1b[?62c").expect("reply");
    writer
        .write_unlogged_input(b"\x1b]52;c;c2VjcmV0\x07")
        .expect("unlogged input");
}

#[test]
fn input_is_logged_and_replies_are_not() {
    let dir = std::env::temp_dir().join(format!("tililix-pty-log-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("temp dir");
    let path = dir.join("pty.log");
    let status = std::process::Command::new(std::env::current_exe().expect("test binary"))
        .args([
            "--exact",
            "write_one_input_and_one_reply",
            "--ignored",
            "--quiet",
        ])
        .env("TILILIX_PTY_LOG", &path)
        .status()
        .expect("the child test runs");
    assert!(status.success(), "the child test failed");
    assert_eq!(std::fs::read(&path).expect("the log was created"), b"typed");
    let mode = std::fs::metadata(&path)
        .expect("log metadata")
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o600, "the log must be private to the user");
    std::fs::remove_dir_all(&dir).expect("cleanup");
}
