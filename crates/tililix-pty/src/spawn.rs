//! Pane process spawning via `forkpty` + `execve`.
//!
//! Everything the child needs (program, argv, envp, cwd) is encoded as C
//! strings here, before the fork; the child itself only `chdir`s and `execve`s
//! (see `crate::ffi`). The parent keeps the master fd and child pid in
//! [`PtyProcess`].

use std::ffi::{CString, OsStr, OsString};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::io::{AsFd, AsRawFd, OwnedFd, RawFd};
use std::sync::Arc;

use crate::{Launch, PtyError};

/// Owns the child process and one reference to the master side of its PTY.
///
/// When dropped, the child is hung up and reaped (see the [`Drop`] impl), so
/// the shell is never leaked as an orphan reparented to init or a zombie
/// nothing waits on. The master fd itself closes when the last
/// [`PtyProcess::master`] clone drops, which may be after this handle.
pub struct PtyProcess {
    /// Master file descriptor, shared with the reader and the writer.
    master_fd: Arc<OwnedFd>,
    /// PID of the child (shell) process.
    child_pid: libc::pid_t,
}

impl PtyProcess {
    /// Returns the raw file descriptor for the master side of the PTY.
    ///
    /// The fd remains valid as long as this `PtyProcess` is alive.
    pub fn master_raw_fd(&self) -> RawFd {
        self.master_fd.as_raw_fd()
    }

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
        set_window_size(self.master_fd.as_raw_fd(), cols, rows, x_pixels, y_pixels)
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

    /// Waits for the child process to exit, returning its exit status.
    ///
    /// This is a blocking call. Returns the raw status from `waitpid`.
    ///
    /// # Errors
    ///
    /// Returns [`PtyError::WaitPid`] if `waitpid` fails.
    pub fn wait(&self) -> Result<i32, PtyError> {
        let mut status: libc::c_int = 0;
        // SAFETY: We pass a valid pid and a valid pointer to status.
        let result = unsafe { libc::waitpid(self.child_pid, &mut status, 0) };
        if result == -1 {
            return Err(PtyError::WaitPid(std::io::Error::last_os_error()));
        }
        Ok(status)
    }

    /// Sends a signal to the child process.
    ///
    /// # Errors
    ///
    /// Returns [`PtyError::Ioctl`] if the `kill` syscall fails.
    pub fn kill(&self, signal: libc::c_int) -> Result<(), PtyError> {
        // SAFETY: We pass a valid pid and signal number.
        let ret = unsafe { libc::kill(self.child_pid, signal) };
        if ret == -1 {
            return Err(PtyError::Ioctl(std::io::Error::last_os_error()));
        }
        Ok(())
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
        let mut status: libc::c_int = 0;
        for _ in 0..attempts {
            // SAFETY: `child_pid` is the pid forked in `ffi::forkpty_execve`; `status`
            // is a valid, initialized out-pointer.
            let pid = unsafe { libc::waitpid(self.child_pid, &mut status, libc::WNOHANG) };
            if pid > 0 {
                return true;
            }
            if pid < 0 && std::io::Error::last_os_error().raw_os_error() == Some(libc::ECHILD) {
                return true;
            }
            // SAFETY: a fixed, small sleep is always sound.
            unsafe { libc::usleep(2_000) };
        }
        false
    }
}

impl Drop for PtyProcess {
    /// Hangs up and reaps the child so a dropped `PtyProcess` never leaks the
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
    /// this method; the fd closes once every [`PtyProcess::master`] clone has
    /// dropped too.
    fn drop(&mut self) {
        // SAFETY: `child_pid` is the pid forked in `ffi::forkpty_execve`; it names a
        // child we have not yet reaped, so both signals target a valid pid.
        unsafe { libc::kill(self.child_pid, libc::SIGHUP) };
        if self.reap_within(50) {
            return;
        }
        // SAFETY: as above. SIGKILL cannot be caught, so the child is doomed;
        // the second poll collects it once the kernel delivers the signal.
        unsafe { libc::kill(self.child_pid, libc::SIGKILL) };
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
fn set_window_size(
    fd: RawFd,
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
    // SAFETY: We pass a valid fd and a properly initialized winsize struct.
    let ret = unsafe { libc::ioctl(fd, libc::TIOCSWINSZ, &ws) };
    if ret == -1 {
        return Err(PtyError::Ioctl(std::io::Error::last_os_error()));
    }
    Ok(())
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
) -> Result<PtyProcess, PtyError> {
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
    let (master_fd, child_pid) = crate::ffi::forkpty_execve(
        &program,
        &null_terminated(&argv),
        &null_terminated(&envp),
        &cwd,
        &size,
    )
    .map_err(PtyError::ForkPty)?;
    let process = PtyProcess {
        master_fd: Arc::new(master_fd),
        child_pid,
    };
    // The reader and the writer rely on EAGAIN rather than blocking. On
    // failure, dropping `process` hangs up and reaps the child.
    crate::ffi::set_nonblocking(process.master_fd.as_fd()).map_err(PtyError::Fcntl)?;
    Ok(process)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Spawns `argv` in `/` with this process's environment on an 80x24 PTY.
    fn spawn_argv(argv: &[&str]) -> PtyProcess {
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
        unsafe { libc::kill(pid, 0) == 0 }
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
        let process = spawn_argv(&["/bin/true"]);
        process.wait().expect("child exits");
        assert_eq!(process.cwd(), None);
    }

    /// Dropping a [`PtyProcess`] hangs up and reaps its child, so a shell whose
    /// terminal is torn down is neither orphaned nor left a zombie.
    ///
    /// A long `sleep` stands in for a shell that would otherwise outlive the
    /// handle; without the `Drop` reap it would linger well past the test.
    #[test]
    fn drop_hangs_up_and_reaps_the_child() {
        let process = spawn_argv(&["/bin/sleep", "60"]);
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
        // `trap '' HUP` makes the shell ignore the hangup; give it a beat to
        // install the trap before dropping, so the SIGHUP we send is genuinely
        // ignored and the fallback (not the fast path) does the reaping.
        let process = spawn_argv(&["/bin/sh", "-c", "trap '' HUP; sleep 60"]);
        let pid = process.child_pid();
        std::thread::sleep(std::time::Duration::from_millis(50));
        assert!(pid_exists(pid), "child should be alive before drop");

        drop(process);

        assert!(
            !pid_exists(pid),
            "a SIGHUP-ignoring child should still be SIGKILLed and reaped on drop"
        );
    }

    /// Dropping the process releases only its own reference: a reader or
    /// writer holding [`PtyProcess::master`] keeps the fd open until it drops.
    #[test]
    fn the_master_outlives_the_process_while_shared() {
        let process = spawn_argv(&["/bin/sleep", "5"]);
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
        let process = spawn_argv(&["/bin/sleep", "5"]);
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
}
