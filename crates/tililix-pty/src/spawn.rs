//! Shell process spawning via `forkpty`.
//!
//! Creates a PTY pair using `libc::forkpty`, forks the process, and execs
//! the user's shell in the child. The parent receives ownership of the
//! master file descriptor and the child PID through [`PtyProcess`].

use std::ffi::{CStr, CString};
use std::os::unix::io::{AsRawFd, FromRawFd, OwnedFd, RawFd};

use crate::PtyError;

/// Owns the master side of a PTY pair and the child process ID.
///
/// When dropped, the child is hung up and reaped (see the [`Drop`] impl),
/// then the master fd is closed via [`OwnedFd`] — so dropping a `PtyProcess`
/// tears the shell down cleanly instead of leaking it as an orphan reparented
/// to init or a zombie nothing ever waits on.
pub struct PtyProcess {
    /// Master file descriptor (owning).
    master_fd: OwnedFd,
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
            // SAFETY: `child_pid` is the pid forked in `forkpty_exec`; `status`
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
    /// freeze. `master_fd` stays open throughout — fields drop *after* this
    /// method — and closes immediately afterwards.
    fn drop(&mut self) {
        // SAFETY: `child_pid` is the pid forked in `forkpty_exec`; it names a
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

/// Sets the `FD_CLOEXEC` flag on a file descriptor.
///
/// This ensures the fd is automatically closed in child processes after exec.
///
/// # Errors
///
/// Returns [`PtyError::Fcntl`] if the `fcntl` call fails.
fn set_cloexec(fd: RawFd) -> Result<(), PtyError> {
    // SAFETY: F_GETFD and F_SETFD are safe flag operations on a valid fd.
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFD) };
    if flags == -1 {
        return Err(PtyError::Fcntl(std::io::Error::last_os_error()));
    }
    let ret = unsafe { libc::fcntl(fd, libc::F_SETFD, flags | libc::FD_CLOEXEC) };
    if ret == -1 {
        return Err(PtyError::Fcntl(std::io::Error::last_os_error()));
    }
    Ok(())
}

/// Determines the user's shell from the `SHELL` environment variable.
///
/// Falls back to `/bin/sh` if `SHELL` is not set or is not valid UTF-8.
fn user_shell() -> CString {
    std::env::var("SHELL")
        .ok()
        .and_then(|s| CString::new(s).ok())
        .unwrap_or_else(|| CString::new("/bin/sh").expect("static string is valid CString"))
}

/// Core forkpty + exec logic, shared by [`spawn_shell`] and [`spawn_command`].
///
/// Forks via `forkpty`, sets the initial window size (including pixel
/// dimensions), and execs `program` with the given `argv` in the child.
/// If `cwd` is `Some`, the child changes to that directory before exec.
/// Returns the [`PtyProcess`] in the parent.
///
/// The `cwd` parameter accepts a pre-allocated [`CStr`] so that no heap
/// allocation occurs between `fork` and `exec` (async-signal-safety).
///
/// # Errors
///
/// Returns [`PtyError::ForkPty`] if `forkpty` fails.
fn forkpty_exec(
    program: &CString,
    argv: &[*const libc::c_char],
    cols: u16,
    rows: u16,
    x_pixels: u16,
    y_pixels: u16,
    cwd: Option<&CStr>,
) -> Result<PtyProcess, PtyError> {
    let mut master_fd: RawFd = -1;

    let ws = libc::winsize {
        ws_row: rows,
        ws_col: cols,
        ws_xpixel: x_pixels,
        ws_ypixel: y_pixels,
    };

    // SAFETY: forkpty allocates a PTY pair, sets the slave's window size,
    // and forks. We pass a valid pointer for master_fd and a properly
    // initialized winsize struct.
    let child_pid =
        unsafe { libc::forkpty(&mut master_fd, std::ptr::null_mut(), std::ptr::null(), &ws) };

    if child_pid < 0 {
        return Err(PtyError::ForkPty(std::io::Error::last_os_error()));
    }

    if child_pid == 0 {
        // === Child process ===
        // Change to requested working directory if specified.
        // The CStr was pre-allocated by the caller — no heap allocation here.
        if let Some(dir) = cwd {
            // SAFETY: chdir is async-signal-safe; dir is a valid
            // null-terminated path. Failure is silently ignored — the
            // child falls back to the parent's cwd.
            unsafe {
                libc::chdir(dir.as_ptr());
            }
        }

        // Set terminal environment variables for the child process.
        // SAFETY: setenv is async-signal-safe on Linux (glibc), so it
        // is safe to call between fork and exec.
        unsafe {
            let colorterm = CString::new("COLORTERM").unwrap();
            let truecolor = CString::new("truecolor").unwrap();
            libc::setenv(colorterm.as_ptr(), truecolor.as_ptr(), 1);

            let term_program = CString::new("TERM_PROGRAM").unwrap();
            let tililix_val = CString::new("tililix").unwrap();
            libc::setenv(term_program.as_ptr(), tililix_val.as_ptr(), 1);

            // SAFETY: program and argv are valid CStrings/pointers. execvp
            // replaces the process image; if it returns, it failed.
            libc::execvp(program.as_ptr(), argv.as_ptr());
            // If we get here, exec failed. Use _exit to avoid double
            // cleanup (this is a forked child).
            libc::_exit(127);
        }
    }

    // === Parent process ===
    set_cloexec(master_fd)?;

    // SAFETY: forkpty returned a valid, open file descriptor in master_fd.
    let owned_fd = unsafe { OwnedFd::from_raw_fd(master_fd) };

    Ok(PtyProcess {
        master_fd: owned_fd,
        child_pid,
    })
}

/// Spawns a new shell process in a freshly allocated PTY.
///
/// Uses `libc::forkpty` to create a pseudoterminal pair and fork. The child
/// process execs the given `shell` (or the user's default from `$SHELL`,
/// falling back to `/bin/sh`). If `cwd` is `Some`, the child changes to
/// that directory before exec.
///
/// The initial terminal size is set to `cols` x `rows` with pixel dimensions
/// `x_pixels` x `y_pixels` before the child execs.
///
/// # Errors
///
/// Returns [`PtyError::ForkPty`] if `forkpty` fails, or [`PtyError::Fcntl`]
/// if setting CLOEXEC fails.
///
/// # Safety note
///
/// This function calls `fork` internally. Between `fork` and `exec` in the
/// child, only async-signal-safe functions are used.
pub fn spawn_shell(
    cols: u16,
    rows: u16,
    x_pixels: u16,
    y_pixels: u16,
    shell: Option<&str>,
    cwd: Option<&std::path::Path>,
) -> Result<PtyProcess, PtyError> {
    let shell_cmd = match shell {
        Some(s) if !s.is_empty() => CString::new(s).unwrap_or_else(|_| user_shell()),
        _ => user_shell(),
    };
    let shell_basename = shell_cmd
        .to_bytes()
        .rsplit(|&b| b == b'/')
        .next()
        .map(|b| {
            // Login shell: prefix with '-'
            let mut name = vec![b'-'];
            name.extend_from_slice(b);
            CString::new(name).expect("basename derived from valid CString")
        })
        .unwrap_or_else(|| shell_cmd.clone());

    // Pre-allocate the CString for cwd before fork (async-signal-safety).
    let cwd_cstr = match cwd {
        Some(dir) => match CString::new(dir.as_os_str().as_encoded_bytes()) {
            Ok(c) => Some(c),
            Err(_) => {
                log::warn!("working directory contains a null byte, using parent cwd");
                None
            }
        },
        None => None,
    };

    let argv: [*const libc::c_char; 2] = [shell_basename.as_ptr(), std::ptr::null()];
    forkpty_exec(
        &shell_cmd,
        &argv,
        cols,
        rows,
        x_pixels,
        y_pixels,
        cwd_cstr.as_deref(),
    )
}

/// Spawns a command with arguments in a freshly allocated PTY.
///
/// Unlike [`spawn_shell`], this runs an arbitrary program instead of the
/// user's shell. Useful for running specific commands (e.g., `/bin/sh --norc`)
/// or for testing.
///
/// The initial terminal size is set to `cols` x `rows` with pixel dimensions
/// `x_pixels` x `y_pixels` before the child execs.
///
/// # Errors
///
/// Returns [`PtyError::ForkPty`] if `forkpty` fails, or [`PtyError::Fcntl`]
/// if setting CLOEXEC fails.
pub fn spawn_command(
    program: &str,
    args: &[&str],
    cols: u16,
    rows: u16,
    x_pixels: u16,
    y_pixels: u16,
) -> Result<PtyProcess, PtyError> {
    let c_program = CString::new(program)
        .map_err(|_| PtyError::ForkPty(std::io::Error::other("program path contains NUL byte")))?;

    let c_args: Vec<CString> = std::iter::once(program)
        .chain(args.iter().copied())
        .map(|a| {
            CString::new(a)
                .map_err(|_| PtyError::ForkPty(std::io::Error::other("argument contains NUL byte")))
        })
        .collect::<Result<_, _>>()?;

    let mut argv_ptrs: Vec<*const libc::c_char> = c_args.iter().map(|a| a.as_ptr()).collect();
    argv_ptrs.push(std::ptr::null());

    forkpty_exec(&c_program, &argv_ptrs, cols, rows, x_pixels, y_pixels, None)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Returns whether `pid` still names a live (or unreaped) process.
    ///
    /// `kill(pid, 0)` performs no signal delivery — it only probes existence.
    /// `ESRCH` means the pid is gone: exited *and* reaped.
    fn pid_exists(pid: libc::pid_t) -> bool {
        unsafe { libc::kill(pid, 0) == 0 }
    }

    /// Dropping a [`PtyProcess`] hangs up and reaps its child, so a shell whose
    /// terminal is torn down is neither orphaned nor left a zombie.
    ///
    /// A long `sleep` stands in for a shell that would otherwise outlive the
    /// handle; without the `Drop` reap it would linger well past the test.
    #[test]
    fn drop_hangs_up_and_reaps_the_child() {
        let process = spawn_command("/bin/sleep", &["60"], 80, 24, 0, 0)
            .expect("spawn /bin/sleep should succeed");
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
        let process = spawn_command("/bin/sh", &["-c", "trap '' HUP; sleep 60"], 80, 24, 0, 0)
            .expect("spawn /bin/sh should succeed");
        let pid = process.child_pid();
        std::thread::sleep(std::time::Duration::from_millis(50));
        assert!(pid_exists(pid), "child should be alive before drop");

        drop(process);

        assert!(
            !pid_exists(pid),
            "a SIGHUP-ignoring child should still be SIGKILLed and reaped on drop"
        );
    }
}
