//! Pane process spawning: a close-on-exec PTY pair, `fork`, `execve`.
//!
//! Everything the child needs (program, argv, envp, cwd) is encoded as C
//! strings here, before the fork; the child itself only `chdir`s and `execve`s
//! (see `crate::ffi`). The parent keeps the master fd and child pid in
//! [`LocalProcess`].

use std::ffi::{CString, OsStr, OsString};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::io::{AsFd, BorrowedFd, OwnedFd};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use crate::{Launch, PtyError};

/// Owns the child process and one reference to the master side of its PTY.
///
/// When dropped, the child is hung up and reaped (see the [`Drop`] impl), so
/// the shell is never leaked as an orphan reparented to init or a zombie
/// nothing waits on. The master fd itself closes when the last
/// [`LocalProcess::master`] clone drops, which may be after this handle.
pub struct LocalProcess {
    /// Master file descriptor, shared with the reader and the writer.
    master_fd: Arc<OwnedFd>,
    /// PID of the child (shell) process.
    child_pid: libc::pid_t,
    /// Set once the child was reaped (by `wait`, `try_wait` or `Drop`), so its
    /// pid, which the kernel may hand to another process, is never signalled.
    reaped: AtomicBool,
}

impl LocalProcess {
    /// The master fd shared with the reader and the writer; it closes when the last holder drops.
    pub fn master(&self) -> Arc<OwnedFd> {
        Arc::clone(&self.master_fd)
    }

    /// Returns the child (shell) process ID.
    pub fn child_pid(&self) -> libc::pid_t {
        self.child_pid
    }

    /// Resizes the PTY to the given dimensions.
    ///
    /// Sends a `TIOCSWINSZ` ioctl on the master fd to inform the child
    /// process of the new terminal size. Includes pixel dimensions so that
    /// applications querying `TIOCGWINSZ` (e.g. `kitten icat`) receive
    /// non-zero `ws_xpixel` / `ws_ypixel` values.
    ///
    /// # Errors
    ///
    /// Returns [`PtyError::Ioctl`] if the ioctl call fails.
    pub fn resize(
        &self,
        cols: u16,
        rows: u16,
        x_pixels: u16,
        y_pixels: u16,
    ) -> Result<(), PtyError> {
        set_window_size(self.master_fd.as_fd(), cols, rows, x_pixels, y_pixels)
    }

    /// The directory of the job running in the foreground on this PTY,
    /// read from `/proc`; falls back to the child's own directory.
    ///
    /// `None` when neither can be read: the child exited, or the foreground
    /// job belongs to another user (`sudo`). The result may name a directory
    /// that has since been deleted (`" (deleted)"` suffix); callers must
    /// check it still is one before using it.
    pub fn cwd(&self) -> Option<std::path::PathBuf> {
        let proc_cwd = |pid: libc::pid_t| std::fs::read_link(format!("/proc/{pid}/cwd")).ok();
        crate::ffi::foreground_pgrp(self.master_fd.as_fd())
            .and_then(proc_cwd)
            .or_else(|| proc_cwd(self.child_pid))
    }

    /// The job holding this PTY's foreground when it is not the child itself:
    /// a command the shell is running, as opposed to the shell at its prompt.
    ///
    /// Tilix's test: the foreground process group differs from the child's
    /// pid. A job-control shell leads its own group and hands the foreground
    /// to each job it runs, so it is idle exactly when it holds the
    /// foreground. A child without job control (`sh -c 'make'`) never gives
    /// the foreground away and reads as idle, as in Tilix. `None` too once
    /// the PTY has no foreground group (the child is gone).
    pub fn foreground_job(&self) -> Option<ForegroundJob> {
        let pgid = crate::ffi::foreground_pgrp(self.master_fd.as_fd())?;
        (pgid != self.child_pid).then(|| ForegroundJob {
            pgid,
            name: process_name(pgid),
        })
    }

    /// Who holds the PTY's foreground, telling "the shell at its prompt" from
    /// "cannot be read" (the child exited, or the PTY has no foreground group),
    /// which [`Self::foreground_job`] folds into `None`.
    pub fn foreground_state(&self) -> ForegroundState {
        match crate::ffi::foreground_pgrp(self.master_fd.as_fd()) {
            None => ForegroundState::Unreadable,
            Some(pgid) if pgid == self.child_pid => ForegroundState::Shell,
            Some(pgid) => ForegroundState::Job(ForegroundJob {
                pgid,
                name: process_name(pgid),
            }),
        }
    }

    /// The command name of the child itself (`/proc/<pid>/comm`), which follows an `exec`:
    /// `sh -c 'exec sleep 30'` reads `sleep` once it ran. `None` once the child is gone.
    pub fn child_name(&self) -> Option<String> {
        process_name(self.child_pid)
    }

    /// Waits for the child process to exit, returning its exit status and
    /// recording that it was reaped.
    ///
    /// This is a blocking call. Returns the raw status from `waitpid`.
    ///
    /// # Errors
    ///
    /// Returns [`PtyError::WaitPid`] if `waitpid` fails.
    pub fn wait(&self) -> Result<i32, PtyError> {
        let (_, status) = crate::ffi::waitpid(self.child_pid, 0).map_err(PtyError::WaitPid)?;
        self.reaped.store(true, Ordering::Release);
        Ok(status)
    }

    /// Reaps the child if it already exited, without blocking: its raw wait
    /// status, or `None` while it runs (and after it was reaped).
    ///
    /// # Errors
    ///
    /// [`PtyError::WaitPid`] if `waitpid` fails for another reason than a signal.
    pub fn try_wait(&self) -> Result<Option<i32>, PtyError> {
        if self.is_reaped() {
            return Ok(None);
        }
        match crate::ffi::waitpid(self.child_pid, libc::WNOHANG) {
            Ok((0, _)) => Ok(None),
            Ok((_, status)) => {
                self.reaped.store(true, Ordering::Release);
                Ok(Some(status))
            }
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => Ok(None),
            Err(e) => Err(PtyError::WaitPid(e)),
        }
    }

    /// Whether the child was already reaped.
    pub(crate) fn is_reaped(&self) -> bool {
        self.reaped.load(Ordering::Acquire)
    }

    /// Sends a signal to the child process.
    ///
    /// # Errors
    ///
    /// Returns [`PtyError::Ioctl`] if the `kill` syscall fails, or if the child
    /// was already reaped (its pid may belong to another process now).
    ///
    /// The reaped check and `kill(2)` are two steps: call this from the thread
    /// that owns the process, never concurrently with `wait`, `try_wait` or
    /// drop on another thread, or a just-reaped pid could still be signalled.
    pub fn kill(&self, signal: libc::c_int) -> Result<(), PtyError> {
        if self.is_reaped() {
            return Err(PtyError::Ioctl(std::io::Error::from_raw_os_error(
                libc::ESRCH,
            )));
        }
        crate::ffi::kill(self.child_pid, signal).map_err(PtyError::Ioctl)
    }

    /// Polls `waitpid(WNOHANG)` up to `attempts` times, ~2 ms apart, reporting
    /// whether the child was reaped or is already gone.
    ///
    /// Bounded by construction — it never blocks — so it is safe on the GTK
    /// main thread during widget disposal. A `-1` return is *not* a reap: only
    /// `pid > 0` (reaped here) and `ECHILD` (already reaped elsewhere) end the
    /// poll; `EINTR` (a signal such as `SIGCHLD` from this very child landing
    /// mid-call) and `0` (still running) wait and retry.
    fn reap_within(&self, attempts: u32) -> bool {
        for _ in 0..attempts {
            match crate::ffi::waitpid(self.child_pid, libc::WNOHANG) {
                Ok((pid, _)) if pid > 0 => {
                    self.reaped.store(true, Ordering::Release);
                    return true;
                }
                Err(e) if e.raw_os_error() == Some(libc::ECHILD) => {
                    self.reaped.store(true, Ordering::Release);
                    return true;
                }
                _ => {}
            }
            std::thread::sleep(std::time::Duration::from_micros(2_000));
        }
        false
    }
}

/// A job in a PTY's foreground other than the pane's own process; see
/// [`LocalProcess::foreground_job`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ForegroundJob {
    /// The process group id, which is also its leader's pid.
    pub pgid: libc::pid_t,
    /// The group leader's command name (`/proc/<pgid>/comm`, at most 15
    /// bytes); `None` when `/proc` does not show it.
    pub name: Option<String>,
}

/// The PTY's foreground, as [`LocalProcess::foreground_state`] reads it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ForegroundState {
    /// The pane's own process holds it: a shell at its prompt.
    Shell,
    /// Another job holds it.
    Job(ForegroundJob),
    /// The foreground group cannot be read.
    Unreadable,
}

/// The command name of `pid` from `/proc/<pid>/comm`, without its newline.
fn process_name(pid: libc::pid_t) -> Option<String> {
    let comm = std::fs::read(format!("/proc/{pid}/comm")).ok()?;
    let comm = comm.strip_suffix(b"\n").unwrap_or(&comm);
    (!comm.is_empty()).then(|| String::from_utf8_lossy(comm).into_owned())
}

impl Drop for LocalProcess {
    /// Hangs up and reaps the child so a dropped `LocalProcess` never leaks the
    /// shell — neither as an orphan reparented to init nor as a zombie no one
    /// waits on.
    ///
    /// Two bounded phases, because drop runs on the GTK main thread during
    /// widget disposal and must never hang the UI — not even for a child that
    /// ignores `SIGHUP` (`trap '' HUP`):
    ///   1. `SIGHUP` (the terminal-hangup a shell exits on, carrying its
    ///      foreground job with it), then a brief grace period to exit.
    ///   2. If it outlives that, `SIGKILL` (uncatchable) and a final reap.
    ///
    /// Each phase is [`Self::reap_within`], ~100 ms of non-blocking polling, so
    /// a wedged child costs at most a brief bounded delay, never an indefinite
    /// freeze. This handle's reference to the master fd is released after
    /// this method; the fd closes once every [`LocalProcess::master`] clone has
    /// dropped too.
    fn drop(&mut self) {
        if self.is_reaped() {
            return;
        }
        // `child_pid` is the pid forked in `ffi::fork_pty_execve`, a child not yet
        // reaped, so both signals target it and no reused pid.
        let _ = crate::ffi::kill(self.child_pid, libc::SIGHUP);
        if self.reap_within(50) {
            return;
        }
        // SIGKILL cannot be caught, so the child is doomed; the second poll
        // collects it once the kernel delivers the signal.
        let _ = crate::ffi::kill(self.child_pid, libc::SIGKILL);
        self.reap_within(50);
    }
}

/// Sets the terminal window size on the given file descriptor.
///
/// Includes pixel dimensions (`ws_xpixel`, `ws_ypixel`) so that applications
/// querying `TIOCGWINSZ` (e.g. `kitten icat`) can determine the physical
/// size of the terminal in pixels.
///
/// # Errors
///
/// Returns [`PtyError::Ioctl`] if the `TIOCSWINSZ` ioctl fails.
pub(crate) fn set_window_size(
    fd: BorrowedFd<'_>,
    cols: u16,
    rows: u16,
    x_pixels: u16,
    y_pixels: u16,
) -> Result<(), PtyError> {
    let ws = libc::winsize {
        ws_row: rows,
        ws_col: cols,
        ws_xpixel: x_pixels,
        ws_ypixel: y_pixels,
    };
    crate::ffi::set_window_size(fd, &ws).map_err(PtyError::Ioctl)
}

/// [`set_window_size`] on an owned master fd.
pub(crate) fn set_window_size_on(
    master: &OwnedFd,
    cols: u16,
    rows: u16,
    x_pixels: u16,
    y_pixels: u16,
) -> Result<(), PtyError> {
    set_window_size(master.as_fd(), cols, rows, x_pixels, y_pixels)
}

/// Encodes `s` for a C API, refusing interior NUL bytes; `what` names it in the error.
fn c_string(s: &OsStr, what: &'static str) -> Result<CString, PtyError> {
    CString::new(s.as_bytes()).map_err(|_| PtyError::Nul(what))
}

/// A NULL-terminated pointer array into `strings`, valid while `strings` lives.
fn null_terminated(strings: &[CString]) -> Vec<*const libc::c_char> {
    strings
        .iter()
        .map(|s| s.as_ptr())
        .chain(std::iter::once(std::ptr::null()))
        .collect()
}

/// Spawns `launch` on a fresh PTY of `size`, with exactly `env` as its environment.
///
/// # Errors
///
/// [`PtyError::Nul`] if any string holds a NUL byte (nothing is forked),
/// [`PtyError::ForkPty`] if the fork fails, or [`PtyError::Fcntl`] if the
/// master cannot be made non-blocking (the child is reaped).
pub(crate) fn spawn(
    launch: &Launch,
    env: &[(OsString, OsString)],
    size: libc::winsize,
) -> Result<LocalProcess, PtyError> {
    let program = c_string(launch.program().as_os_str(), "the program path")?;
    let cwd = c_string(launch.cwd().as_os_str(), "the working directory")?;
    let argv = launch
        .argv()
        .iter()
        .map(|arg| c_string(arg, "an argument"))
        .collect::<Result<Vec<_>, _>>()?;
    let envp = env
        .iter()
        .map(|(key, value)| {
            let mut entry = key.clone();
            entry.push("=");
            entry.push(value);
            c_string(&entry, "an environment variable")
        })
        .collect::<Result<Vec<_>, _>>()?;
    let (master_fd, child_pid) = crate::ffi::fork_pty_execve(
        &program,
        &null_terminated(&argv),
        &null_terminated(&envp),
        &cwd,
        &size,
    )
    .map_err(PtyError::ForkPty)?;
    let process = LocalProcess {
        master_fd: Arc::new(master_fd),
        child_pid,
        reaped: AtomicBool::new(false),
    };
    // The reader and the writer rely on EAGAIN rather than blocking. On
    // failure, dropping `process` hangs up and reaps the child.
    crate::ffi::set_nonblocking(process.master_fd.as_fd()).map_err(PtyError::Fcntl)?;
    Ok(process)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::io::AsRawFd;

    /// Spawns `argv` in `/` with this process's environment on an 80x24 PTY.
    fn spawn_argv(argv: &[&str]) -> LocalProcess {
        let argv: Vec<std::ffi::OsString> = argv.iter().map(std::ffi::OsString::from).collect();
        let launch =
            Launch::command(&argv, std::path::Path::new("/")).expect("test program exists");
        let env: Vec<_> = std::env::vars_os().collect();
        let size = libc::winsize {
            ws_row: 24,
            ws_col: 80,
            ws_xpixel: 0,
            ws_ypixel: 0,
        };
        spawn(&launch, &env, size).expect("spawn should succeed")
    }

    /// Returns whether `pid` still names a live (or unreaped) process.
    ///
    /// `kill(pid, 0)` performs no signal delivery — it only probes existence.
    /// `ESRCH` means the pid is gone: exited *and* reaped.
    fn pid_exists(pid: libc::pid_t) -> bool {
        crate::ffi::kill(pid, 0).is_ok()
    }

    /// Polls `condition` until it holds; panics naming `what` after 10 s.
    fn wait_until(what: &str, mut condition: impl FnMut() -> bool) {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while !condition() {
            assert!(std::time::Instant::now() < deadline, "never {what}");
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
    }

    /// `cwd` follows a `cd` made after spawn (the child starts in `/`).
    #[test]
    fn cwd_follows_the_child_after_cd() {
        let process = spawn_argv(&["/bin/sh", "-c", "cd /tmp && exec sleep 5"]);
        let tmp = std::fs::canonicalize("/tmp").expect("/tmp exists");
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while process.cwd().as_deref() != Some(tmp.as_path()) {
            assert!(
                std::time::Instant::now() < deadline,
                "cwd stayed {:?}",
                process.cwd()
            );
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }

    /// An exited, reaped child has no directory to report.
    #[test]
    fn cwd_is_none_once_the_child_is_gone() {
        let process = spawn_argv(&["/bin/sh", "-c", "exit 0"]);
        process.wait().expect("child exits");
        assert_eq!(process.cwd(), None);
    }

    /// Dropping a [`LocalProcess`] hangs up and reaps its child, so a shell whose
    /// terminal is torn down is neither orphaned nor left a zombie.
    ///
    /// A long `sleep` stands in for a shell that would otherwise outlive the
    /// handle; without the `Drop` reap it would linger well past the test.
    #[test]
    fn drop_hangs_up_and_reaps_the_child() {
        let process = spawn_argv(&["/bin/sh", "-c", "exec sleep 60"]);
        let pid = process.child_pid();

        assert!(pid_exists(pid), "child should be alive before drop");

        drop(process);

        assert!(
            !pid_exists(pid),
            "child pid should be gone (reaped) immediately after drop"
        );
        assert_eq!(
            std::io::Error::last_os_error().raw_os_error(),
            Some(libc::ESRCH),
            "the probe should fail with ESRCH — the child is gone, not merely unwaited-for"
        );
    }

    /// A child that ignores `SIGHUP` is still gone after drop: the reaper
    /// escalates to `SIGKILL` once the hangup grace period lapses. Exercises the
    /// force-kill fallback rather than only the fast SIGHUP-exit path.
    #[test]
    fn drop_force_kills_a_child_that_ignores_hup() {
        // `trap '' HUP` makes the shell ignore the hangup; wait until the kernel
        // shows SIGHUP ignored (bit 0 of `SigIgn`) before dropping, so the SIGHUP
        // we send is genuinely ignored and the fallback (not the fast path) does
        // the reaping.
        let process = spawn_argv(&["/bin/sh", "-c", "trap '' HUP; sleep 60"]);
        let pid = process.child_pid();
        wait_until("ignored SIGHUP", || {
            std::fs::read_to_string(format!("/proc/{pid}/status"))
                .ok()
                .and_then(|status| {
                    let mask = status.lines().find_map(|l| l.strip_prefix("SigIgn:"))?;
                    u64::from_str_radix(mask.trim(), 16).ok()
                })
                .is_some_and(|mask| mask & 1 != 0)
        });
        assert!(pid_exists(pid), "child should be alive before drop");

        drop(process);

        assert!(
            !pid_exists(pid),
            "a SIGHUP-ignoring child should still be SIGKILLed and reaped on drop"
        );
    }

    /// Dropping the process releases only its own reference: a reader or
    /// writer holding [`LocalProcess::master`] keeps the fd open until it drops.
    #[test]
    fn the_master_outlives_the_process_while_shared() {
        let process = spawn_argv(&["/bin/sh", "-c", "exec sleep 5"]);
        let master = process.master();
        assert_eq!(Arc::strong_count(&master), 2);
        drop(process);
        assert_eq!(
            Arc::strong_count(&master),
            1,
            "the process kept a reference"
        );
        let target = std::fs::read_link(format!("/proc/self/fd/{}", master.as_raw_fd()))
            .expect("the fd is still open");
        assert!(
            target.to_string_lossy().contains("ptmx"),
            "the fd now names {target:?}"
        );
    }

    /// The master is non-blocking from spawn on: reading a silent child
    /// returns `WouldBlock` at once instead of blocking the caller.
    #[test]
    fn the_master_is_non_blocking() {
        use std::io::Read;
        let process = spawn_argv(&["/bin/sh", "-c", "exec sleep 5"]);
        let mut master = std::fs::File::from(process.master().try_clone().expect("dup the master"));
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut buf = [0u8; 64];
            let _ = tx.send(master.read(&mut buf).map_err(|e| e.kind()));
        });
        let result = rx
            .recv_timeout(std::time::Duration::from_secs(2))
            .expect("the read blocked: the master is in blocking mode");
        assert_eq!(result, Err(std::io::ErrorKind::WouldBlock));
    }

    /// Polls `process.foreground_job()` until `done` holds, for at most 5 s.
    fn wait_for_job(
        process: &LocalProcess,
        done: impl Fn(&Option<ForegroundJob>) -> bool,
    ) -> Option<ForegroundJob> {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        loop {
            let job = process.foreground_job();
            if done(&job) {
                return job;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "the foreground job stayed {job:?}"
            );
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }

    #[test]
    fn a_child_holding_the_foreground_runs_no_job() {
        let process = spawn_argv(&["/bin/sh", "-c", "exec sleep 30"]);
        let pid = process.child_pid();
        wait_until("exec'd sleep", || {
            process_name(pid).as_deref() == Some("sleep")
        });
        assert_eq!(process.foreground_job(), None);
    }

    #[test]
    fn a_shell_running_a_command_reports_it_until_it_ends() {
        // `set -m` turns job control on, so `sleep` gets its own process
        // group and the foreground, as at an interactive prompt; the `exec`
        // then puts the shell's own pid back in the foreground.
        let process = spawn_argv(&["/bin/sh", "-c", "set -m; sleep 0.5; exec sleep 30"]);
        let job = wait_for_job(&process, Option::is_some).expect("a job");
        assert_ne!(job.pgid, process.child_pid());
        assert_eq!(job.name.as_deref(), Some("sleep"));
        wait_for_job(&process, Option::is_none);
    }

    #[test]
    fn a_gone_child_runs_no_job() {
        let process = spawn_argv(&["/bin/sh", "-c", "exit 0"]);
        process.wait().expect("child exits");
        assert_eq!(process.foreground_job(), None);
    }

    #[test]
    fn process_name_reads_comm_without_the_newline() {
        let own = std::fs::read_to_string("/proc/self/comm").expect("own comm");
        assert_eq!(
            process_name(std::process::id() as libc::pid_t).as_deref(),
            Some(own.trim_end_matches('\n'))
        );
        assert_eq!(process_name(-1), None);
    }

    /// `try_wait` reports a running child as `None`, then its status once it is gone.
    #[test]
    fn try_wait_reaps_without_blocking() {
        let process = spawn_argv(&["/bin/sh", "-c", "exit 3"]);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        let status = loop {
            if let Some(status) = process.try_wait().expect("try_wait") {
                break status;
            }
            assert!(std::time::Instant::now() < deadline, "never exited");
            std::thread::sleep(std::time::Duration::from_millis(2));
        };
        assert_eq!(libc::WEXITSTATUS(status), 3);
        assert_eq!(process.try_wait().expect("second call"), None);
    }

    /// A reaped child's pid may be reused: neither `kill` nor drop may signal it again.
    #[test]
    fn a_reaped_child_is_never_signalled() {
        let process = spawn_argv(&["/bin/sh", "-c", "exit 0"]);
        process.wait().expect("child exits");
        assert!(process.kill(libc::SIGTERM).is_err());
        assert!(process.is_reaped());
    }
}
