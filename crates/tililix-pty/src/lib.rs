//! PTY spawn and async I/O for Tililix.
//!
//! Handles pane process spawning via `forkpty` + `execve`, asynchronous read/write
//! loops using tokio, and terminal resize via `TIOCSWINSZ` ioctl. No
//! terminal emulation or GTK code lives here.
//!
//! # Quick start
//!
//! ```no_run
//! use tililix_pty::{spawn_pty, Launch};
//!
//! # async fn example() -> Result<(), tililix_pty::PtyError> {
//! let launch = Launch::command(&["/bin/sh".into()], std::path::Path::new("/"))?;
//! let env: Vec<_> = std::env::vars_os().collect();
//! let (process, reader, writer) = spawn_pty(&launch, &env, 80, 24, 0, 0)?;
//!
//! let mut buf = [0u8; 4096];
//! let n = reader.read(&mut buf).await?;
//! writer.write_all(b"echo hello\n").await?;
//! process.resize(120, 40, 960, 600)?;
//! # Ok(())
//! # }
//! ```

mod ffi;
mod io;
mod launch;
mod spawn;

pub mod eventfd;
pub mod lock_flag;
pub mod reader;
pub mod sched;
pub mod writer;

pub use io::{AsyncPtyReader, AsyncPtyWriter};
pub use launch::{default_shell, Launch};
pub use spawn::PtyProcess;

use std::os::unix::io::BorrowedFd;

/// Errors that can occur during PTY operations.
#[derive(Debug, thiserror::Error)]
pub enum PtyError {
    /// `forkpty` system call failed.
    #[error("forkpty failed: {0}")]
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

    /// Failed to register fd with tokio's async reactor.
    #[error("async fd registration failed: {0}")]
    AsyncFd(std::io::Error),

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
/// `y_pixels`) with exactly `env` as its environment, and returns async I/O handles.
///
/// Program resolution and the directory check already happened when `launch`
/// was built; here every string is encoded before the fork, so nothing is
/// allocated or `setenv`'d in the child.
///
/// # Errors
///
/// [`PtyError::Nul`], [`PtyError::ForkPty`], or [`PtyError::AsyncFd`].
pub fn spawn_pty(
    launch: &Launch,
    env: &[(std::ffi::OsString, std::ffi::OsString)],
    cols: u16,
    rows: u16,
    x_pixels: u16,
    y_pixels: u16,
) -> Result<(PtyProcess, AsyncPtyReader, AsyncPtyWriter), PtyError> {
    let size = libc::winsize {
        ws_row: rows,
        ws_col: cols,
        ws_xpixel: x_pixels,
        ws_ypixel: y_pixels,
    };
    let process = spawn::spawn(launch, env, size)?;
    wrap_process_with_async_io(process)
}

/// Wraps a [`PtyProcess`] with async reader/writer handles.
///
/// Creates a shared [`AsyncFd`](tokio::io::unix::AsyncFd) registration and
/// returns reader + writer handles that share it.
///
/// # Errors
///
/// Returns [`PtyError::AsyncFd`] if tokio registration fails.
fn wrap_process_with_async_io(
    process: PtyProcess,
) -> Result<(PtyProcess, AsyncPtyReader, AsyncPtyWriter), PtyError> {
    // SAFETY: The raw fd is valid because `process` owns it and will not
    // be dropped before the reader/writer. The caller receives all three
    // in a tuple, so lifetime management is straightforward.
    let fd = unsafe { BorrowedFd::borrow_raw(process.master_raw_fd()) };

    // A single AsyncFd registration is shared between reader and writer,
    // because tokio only permits one registration per fd.
    let shared = io::create_shared_async_fd(fd)?;
    let reader = AsyncPtyReader::from_shared(shared.clone());
    let writer = AsyncPtyWriter::from_shared(shared);

    Ok((process, reader, writer))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;
    use tokio::time::timeout;

    /// Spawns `/bin/sh` (no rc files) in `/` with this process's environment.
    fn spawn_test_shell(
        cols: u16,
        rows: u16,
    ) -> Result<(PtyProcess, AsyncPtyReader, AsyncPtyWriter), PtyError> {
        let launch = Launch::command(&["/bin/sh".into()], std::path::Path::new("/"))?;
        let env: Vec<_> = std::env::vars_os().collect();
        spawn_pty(&launch, &env, cols, rows, 0, 0)
    }

    /// Reads until EOF (the child exited and the PTY hung up) or `dur` elapses.
    async fn read_to_end(reader: &AsyncPtyReader, dur: Duration) -> String {
        let mut out = Vec::new();
        let mut buf = [0u8; 4096];
        let _ = timeout(dur, async {
            while let Ok(n) = reader.read(&mut buf).await {
                if n == 0 {
                    break;
                }
                out.extend_from_slice(&buf[..n]);
            }
        })
        .await;
        String::from_utf8_lossy(&out).into_owned()
    }

    /// The child sees exactly the environment it was given: nothing inherited, nothing added.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn child_gets_exactly_the_given_env() {
        let launch =
            Launch::command(&["env".into()], std::path::Path::new("/")).expect("env is on PATH");
        let env: Vec<(std::ffi::OsString, std::ffi::OsString)> = vec![
            ("TILILIX_A".into(), "1".into()),
            ("TILILIX_B".into(), "two words".into()),
        ];
        let (_process, reader, _writer) =
            spawn_pty(&launch, &env, 80, 24, 0, 0).expect("spawn env");
        let out = read_to_end(&reader, Duration::from_secs(5)).await;
        let mut lines: Vec<&str> = out
            .lines()
            .map(str::trim_end)
            .filter(|l| !l.is_empty())
            .collect();
        lines.sort_unstable();
        assert_eq!(lines, ["TILILIX_A=1", "TILILIX_B=two words"]);
    }

    /// A NUL byte is refused while encoding, before any process exists.
    #[test]
    fn a_nul_byte_fails_before_fork() {
        use std::os::unix::ffi::OsStringExt;
        let argv = ["sh".into(), std::ffi::OsString::from_vec(b"a\0b".to_vec())];
        let launch = Launch::command(&argv, std::path::Path::new("/")).expect("sh resolves");
        let result = spawn_pty(&launch, &[], 80, 24, 0, 0);
        assert!(
            matches!(result, Err(PtyError::Nul(_))),
            "NUL in argv must be refused"
        );
    }

    /// Reads from the PTY until `needle` is found in the accumulated output,
    /// or until `dur` elapses. Returns the full output on success.
    async fn read_until_contains(
        reader: &AsyncPtyReader,
        needle: &str,
        dur: Duration,
    ) -> Result<String, String> {
        let mut accumulated = Vec::new();
        let mut buf = [0u8; 4096];

        let result = timeout(dur, async {
            loop {
                match reader.read(&mut buf).await {
                    Ok(0) => break,
                    Ok(n) => {
                        accumulated.extend_from_slice(&buf[..n]);
                        let text = String::from_utf8_lossy(&accumulated);
                        if text.contains(needle) {
                            return text.into_owned();
                        }
                    }
                    Err(e) => {
                        return format!("read error: {e}");
                    }
                }
            }
            String::from_utf8_lossy(&accumulated).into_owned()
        })
        .await;

        match result {
            Ok(text) if text.contains(needle) => Ok(text),
            Ok(text) => Err(format!(
                "needle {needle:?} not found in output (got {text:?})"
            )),
            Err(_) => {
                let text = String::from_utf8_lossy(&accumulated);
                Err(format!("timed out after {dur:?}, output so far: {text:?}"))
            }
        }
    }

    /// Drains any pending output from the PTY (prompts, etc.).
    async fn drain_output(reader: &AsyncPtyReader) {
        let mut buf = [0u8; 4096];
        // Keep reading until nothing arrives for 200ms.
        while timeout(Duration::from_millis(200), reader.read(&mut buf))
            .await
            .is_ok()
        {}
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn spawn_echo_hello() {
        let (_process, reader, writer) = spawn_test_shell(80, 24).expect("spawn should succeed");

        // Let the shell start and drain its initial output.
        drain_output(&reader).await;

        writer
            .write_all(b"echo hello\n")
            .await
            .expect("write should succeed");

        let result = read_until_contains(&reader, "hello", Duration::from_secs(5)).await;

        // Clean up: send exit so the child terminates.
        let _ = writer.write_all(b"exit\n").await;

        assert!(result.is_ok(), "Expected 'hello' in output: {result:?}");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn spawn_with_specific_dimensions() {
        let (_process, reader, writer) = spawn_test_shell(132, 43).expect("spawn should succeed");

        drain_output(&reader).await;

        writer
            .write_all(b"stty size\n")
            .await
            .expect("write should succeed");

        let result = read_until_contains(&reader, "43 132", Duration::from_secs(5)).await;

        let _ = writer.write_all(b"exit\n").await;

        assert!(
            result.is_ok(),
            "Expected '43 132' in stty output: {result:?}"
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn resize_after_spawn() {
        let (process, reader, writer) = spawn_test_shell(80, 24).expect("spawn should succeed");

        drain_output(&reader).await;

        process
            .resize(200, 50, 0, 0)
            .expect("resize should succeed");

        // Small delay to let the terminal process the SIGWINCH.
        tokio::time::sleep(Duration::from_millis(50)).await;

        writer
            .write_all(b"stty size\n")
            .await
            .expect("write should succeed");

        let result = read_until_contains(&reader, "50 200", Duration::from_secs(5)).await;

        let _ = writer.write_all(b"exit\n").await;

        assert!(
            result.is_ok(),
            "Expected '50 200' in stty output after resize: {result:?}"
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn write_input_received_by_process() {
        let (_process, reader, writer) = spawn_test_shell(80, 24).expect("spawn should succeed");

        drain_output(&reader).await;

        // Use a heredoc to feed a unique marker through the shell.
        writer
            .write_all(b"cat <<'ENDMARKER'\nUNIQUE_TEST_42\nENDMARKER\n")
            .await
            .expect("write should succeed");

        let result = read_until_contains(&reader, "UNIQUE_TEST_42", Duration::from_secs(5)).await;

        let _ = writer.write_all(b"exit\n").await;

        assert!(
            result.is_ok(),
            "Expected 'UNIQUE_TEST_42' in output: {result:?}"
        );
    }
}
