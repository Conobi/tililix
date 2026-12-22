//! PTY spawn and the blocking-style primitives the per-pane parse thread
//! uses: `reader` (read, poll), `eventfd`, `writer` (the single-writer queue)
//! and `sched` (thread priority).
//!
//! Handles pane process spawning (a close-on-exec PTY, `fork`, `execve`) and terminal resize
//! via `TIOCSWINSZ` ioctl. No terminal emulation or GTK code lives here.
//!
//! # Quick start
//!
//! ```no_run
//! use std::os::fd::AsFd;
//! use std::sync::Arc;
//! use tililix_pty::eventfd::EventFd;
//! use tililix_pty::reader::{poll_master, PtyReader, ReadOutcome};
//! use tililix_pty::writer::PtyWriter;
//! use tililix_pty::{spawn_pty, Launch};
//!
//! # fn example() -> Result<(), tililix_pty::PtyError> {
//! let launch = Launch::command(&["/bin/sh".into()], std::path::Path::new("/"))?;
//! let env: Vec<_> = std::env::vars_os().collect();
//! let process = spawn_pty(&launch, &env, 80, 24, 0, 0)?;
//! let wakeup = Arc::new(EventFd::new()?);
//! let writer = PtyWriter::new(process.master(), wakeup.clone());
//! writer.write_input(b"echo hello\n")?;
//! let master = process.master();
//! let reader = PtyReader::new(process.master());
//! let mut buf = [0u8; 4096];
//! if poll_master(master.as_fd(), writer.has_pending(), &wakeup)?.readable {
//!     if let ReadOutcome::Data(n) = reader.read(&mut buf)? {
//!         let _output = &buf[..n];
//!     }
//! }
//! process.resize(120, 40, 960, 600)?;
//! # Ok(())
//! # }
//! ```
//!
//! Every `unsafe` block (fork/exec, ioctl, the raw syscalls) lives in the
//! private `ffi` module, each behind a safe function; the crate root denies
//! `unsafe_code` everywhere else.

#![deny(unsafe_code)]

#[allow(unsafe_code)]
mod ffi;
mod launch;
mod process;
mod spawn;

pub use ffi::trim_heap;

mod agent_process;
pub mod agent_start;
pub mod client;
pub mod eventfd;
pub mod frame;
pub mod host;
pub mod lock_flag;
pub mod mode;
pub mod reader;
pub mod sched;
pub mod terminfo;
pub mod wire;
pub mod writer;

pub use agent_process::AgentProcess;
pub use launch::{command_title, default_shell, Launch, PaneLaunch};
pub use process::PtyProcess;
pub use spawn::{ForegroundJob, ForegroundState, LocalProcess};

/// Errors that can occur during PTY operations.
#[derive(Debug, thiserror::Error)]
pub enum PtyError {
    /// Opening the PTY or forking the child failed.
    #[error("PTY spawn failed: {0}")]
    ForkPty(std::io::Error),

    /// `ioctl` system call (e.g. `TIOCSWINSZ`) failed.
    #[error("ioctl failed: {0}")]
    Ioctl(std::io::Error),

    /// `fcntl` system call failed.
    #[error("fcntl failed: {0}")]
    Fcntl(std::io::Error),

    /// `waitpid` system call failed.
    #[error("waitpid failed: {0}")]
    WaitPid(std::io::Error),

    /// Read from PTY failed.
    #[error("PTY read failed: {0}")]
    Read(std::io::Error),

    /// Write to PTY failed.
    #[error("PTY write failed: {0}")]
    Write(std::io::Error),

    /// `poll` on the master or the eventfd failed.
    #[error("poll failed: {0}")]
    Poll(std::io::Error),

    /// The eventfd could not be created.
    #[error("eventfd failed: {0}")]
    EventFd(std::io::Error),

    /// The program is not an executable file on `PATH` or under the cwd (or argv was empty).
    #[error("command not found: {}", .0.to_string_lossy())]
    CommandNotFound(std::ffi::OsString),

    /// The working directory does not exist or is not a directory.
    #[error("not a directory: {}", .0.display())]
    BadCwd(std::path::PathBuf),

    /// A program path, argument, directory or environment entry holds a NUL byte.
    #[error("{0} contains a NUL byte")]
    Nul(&'static str),
}

/// Spawns `launch` in a new PTY of `cols` x `rows` (pixel size `x_pixels` x
/// `y_pixels`) with exactly `env` as its environment.
///
/// The master is non-blocking and shared through [`PtyProcess::master`]. Program
/// resolution and the directory check already happened when `launch` was built;
/// every string is encoded before the fork, so the child allocates nothing.
///
/// # Errors
///
/// [`PtyError::Nul`], [`PtyError::ForkPty`] or [`PtyError::Fcntl`].
pub fn spawn_pty(
    launch: &Launch,
    env: &[(std::ffi::OsString, std::ffi::OsString)],
    cols: u16,
    rows: u16,
    x_pixels: u16,
    y_pixels: u16,
) -> Result<PtyProcess, PtyError> {
    spawn_local(launch, env, cols, rows, x_pixels, y_pixels).map(PtyProcess::from)
}

/// [`spawn_pty`] returning the concrete [`LocalProcess`], for the host agent,
/// which reaps and hangs up its children itself.
///
/// # Errors
///
/// As [`spawn_pty`].
pub fn spawn_local(
    launch: &Launch,
    env: &[(std::ffi::OsString, std::ffi::OsString)],
    cols: u16,
    rows: u16,
    x_pixels: u16,
    y_pixels: u16,
) -> Result<LocalProcess, PtyError> {
    let size = libc::winsize {
        ws_row: rows,
        ws_col: cols,
        ws_xpixel: x_pixels,
        ws_ypixel: y_pixels,
    };
    spawn::spawn(launch, env, size)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::eventfd::EventFd;
    use crate::reader::{poll_master, PtyReader, ReadOutcome};
    use crate::writer::PtyWriter;
    use std::os::fd::{AsFd, OwnedFd};
    use std::sync::Arc;
    use std::time::Duration;

    /// Spawns `/bin/sh` (no rc files) in `/` with this process's environment.
    fn spawn_test_shell(cols: u16, rows: u16) -> Result<PtyProcess, PtyError> {
        let launch = Launch::command(&["/bin/sh".into()], std::path::Path::new("/"))?;
        let env: Vec<_> = std::env::vars_os().collect();
        spawn_pty(&launch, &env, cols, rows, 0, 0)
    }

    /// Reads `process`'s output until `done` accepts it, EOF, or `limit` passes
    /// (a watchdog thread signals the eventfd the poll also waits on).
    fn read_until(
        process: &PtyProcess,
        limit: Duration,
        mut done: impl FnMut(&str) -> bool,
    ) -> String {
        let wakeup = Arc::new(EventFd::new().expect("eventfd"));
        let watchdog = wakeup.clone();
        std::thread::spawn(move || {
            std::thread::sleep(limit);
            watchdog.signal();
        });
        let master = process.master();
        let reader = PtyReader::new(process.master());
        let mut out = Vec::new();
        let mut buf = [0u8; 4096];
        loop {
            let ready = poll_master(master.as_fd(), false, &wakeup).expect("poll");
            if ready.woken {
                break;
            }
            match reader.read(&mut buf).expect("read") {
                ReadOutcome::Data(n) => {
                    out.extend_from_slice(&buf[..n]);
                    if done(&String::from_utf8_lossy(&out)) {
                        break;
                    }
                }
                ReadOutcome::WouldBlock => {}
                ReadOutcome::Eof => break,
            }
        }
        String::from_utf8_lossy(&out).into_owned()
    }

    /// Writes `bytes` to the shell; small writes always go through at once.
    fn type_into(process: &PtyProcess, bytes: &[u8]) {
        let writer = PtyWriter::new(process.master(), Arc::new(EventFd::new().expect("eventfd")));
        writer.write_input(bytes).expect("write");
    }

    /// The child sees exactly the environment it was given: nothing inherited, nothing added.
    /// `env -0` because coreutils 9.12 quotes values with spaces when writing to a terminal.
    #[test]
    fn child_gets_exactly_the_given_env() {
        let launch = Launch::command(&["env".into(), "-0".into()], std::path::Path::new("/"))
            .expect("env is on PATH");
        let env: Vec<(std::ffi::OsString, std::ffi::OsString)> = vec![
            ("TILILIX_A".into(), "1".into()),
            ("TILILIX_B".into(), "two words".into()),
        ];
        let process = spawn_pty(&launch, &env, 80, 24, 0, 0).expect("spawn env");
        let out = read_until(&process, Duration::from_secs(5), |_| false);
        let mut lines: Vec<&str> = out.split('\0').filter(|l| !l.is_empty()).collect();
        lines.sort_unstable();
        assert_eq!(lines, ["TILILIX_A=1", "TILILIX_B=two words"]);
    }

    /// A NUL byte is refused while encoding, before any process exists.
    #[test]
    fn a_nul_byte_fails_before_fork() {
        use std::os::unix::ffi::OsStringExt;
        let argv = ["sh".into(), std::ffi::OsString::from_vec(b"a\0b".to_vec())];
        let launch = Launch::command(&argv, std::path::Path::new("/")).expect("sh resolves");
        assert!(matches!(
            spawn_pty(&launch, &[], 80, 24, 0, 0),
            Err(PtyError::Nul(_))
        ));
    }

    /// Output that only the command's result contains, never its echo.
    #[test]
    fn input_reaches_the_shell_and_output_comes_back() {
        let process = spawn_test_shell(80, 24).expect("spawn");
        type_into(&process, b"printf 'UNIQUE_%s\\n' 42\n");
        let out = read_until(&process, Duration::from_secs(5), |o| {
            o.contains("UNIQUE_42")
        });
        type_into(&process, b"exit\n");
        assert!(out.contains("UNIQUE_42"), "{out:?}");
    }

    #[test]
    fn spawn_with_specific_dimensions() {
        let process = spawn_test_shell(132, 43).expect("spawn");
        type_into(&process, b"stty size\n");
        let out = read_until(&process, Duration::from_secs(5), |o| o.contains("43 132"));
        type_into(&process, b"exit\n");
        assert!(out.contains("43 132"), "{out:?}");
    }

    #[test]
    fn resize_after_spawn() {
        let process = spawn_test_shell(80, 24).expect("spawn");
        process.resize(200, 50, 0, 0).expect("resize");
        type_into(&process, b"stty size\n");
        let out = read_until(&process, Duration::from_secs(5), |o| o.contains("50 200"));
        type_into(&process, b"exit\n");
        assert!(out.contains("50 200"), "{out:?}");
    }

    /// Reads `reader` until EOF and returns how long after the call EOF came,
    /// or `None` if it had not by `limit` (a watchdog signals the poll's eventfd).
    ///
    /// EOF can lag the child's reap: a child forked by another thread holds
    /// every fd it inherited until its own `execve`.
    fn eof_within(reader: &PtyReader, master: &OwnedFd, limit: Duration) -> Option<Duration> {
        let start = std::time::Instant::now();
        let wakeup = Arc::new(EventFd::new().expect("eventfd"));
        let watchdog = wakeup.clone();
        std::thread::spawn(move || {
            std::thread::sleep(limit);
            watchdog.signal();
        });
        let mut buf = [0u8; 4096];
        loop {
            if poll_master(master.as_fd(), false, &wakeup)
                .expect("poll")
                .woken
            {
                return None;
            }
            if reader.read(&mut buf).expect("read on an open fd") == ReadOutcome::Eof {
                return Some(start.elapsed());
            }
        }
    }

    /// The master stays open while a reader holds it, even after the child is
    /// gone: reads report EOF (EIO), never EBADF on a closed or reused fd.
    #[test]
    fn the_master_outlives_the_process_while_a_reader_holds_it() {
        let process = spawn_test_shell(80, 24).expect("spawn");
        let master = process.master();
        let reader = PtyReader::new(master.clone());
        drop(process); // hangs up and reaps the child
        assert!(eof_within(&reader, &master, Duration::from_secs(10)).is_some());
    }

    /// Children spawned from other threads never keep a PTY being set up:
    /// each shell's master reads EOF once the shell is gone, although the
    /// other children live on.
    #[test]
    fn concurrent_spawns_never_hold_another_pty_open() {
        const SPAWNERS: usize = 8;
        let spawners: Vec<_> = (0..SPAWNERS)
            .map(|_| {
                std::thread::spawn(move || {
                    let sleep = Launch::command(
                        &["/bin/sh".into(), "-c".into(), "exec sleep 60".into()],
                        std::path::Path::new("/"),
                    )
                    .expect("sleep resolves");
                    // Kept until the end: a PTY one of them inherited stays open.
                    let kept: Vec<_> = (0..60)
                        .map(|_| spawn_pty(&sleep, &[], 80, 24, 0, 0).expect("spawn"))
                        .collect();
                    kept
                })
            })
            .collect();
        let mut late = Vec::new();
        let mut shells = 0;
        // A spawner that panics has finished too, so a failing one ends the loop (and the join
        // below fails the test) instead of leaving it spawning shells for ever.
        let deadline = std::time::Instant::now() + Duration::from_secs(120);
        while shells < 20 || !spawners.iter().all(|s| s.is_finished()) {
            assert!(
                std::time::Instant::now() < deadline,
                "the spawners did not finish within two minutes"
            );
            shells += 1;
            let process = spawn_test_shell(80, 24).expect("spawn");
            let master = process.master();
            let reader = PtyReader::new(master.clone());
            drop(process); // hangs up and reaps the shell
            match eof_within(&reader, &master, Duration::from_secs(2)) {
                Some(lag) if lag < Duration::from_millis(500) => {}
                lag => late.push(lag),
            }
        }
        let children: Vec<_> = spawners
            .into_iter()
            .map(|spawner| spawner.join().expect("spawner"))
            .collect();
        drop(children);
        assert!(
            late.is_empty(),
            "{} of {shells} shell PTYs stayed open after their shell was reaped: {late:?}",
            late.len()
        );
    }
}
