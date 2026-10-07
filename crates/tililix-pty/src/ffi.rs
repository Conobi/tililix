//! The crate's raw fork/exec — the only place new `unsafe` lives.

use std::ffi::CStr;
use std::os::unix::io::{AsRawFd, FromRawFd, OwnedFd, RawFd};

/// Forks on a fresh PTY of `size`; the child `chdir`s to `cwd` and `execve`s `program`.
///
/// `argv` and `envp` must be NULL-terminated arrays of pointers into C strings
/// the caller keeps alive across the call. Between fork and exec the child only
/// calls async-signal-safe functions (`chdir`, `execve`, `write`, `_exit`) on
/// memory prepared before the fork. Should `chdir` or `execve` still fail (the
/// filesystem changed since the caller's checks) the child writes a one-line
/// reason on the PTY and exits 126 or 127.
///
/// Returns the master fd, close-on-exec, and the child's pid.
pub(crate) fn forkpty_execve(
    program: &CStr,
    argv: &[*const libc::c_char],
    envp: &[*const libc::c_char],
    cwd: &CStr,
    size: &libc::winsize,
) -> std::io::Result<(OwnedFd, libc::pid_t)> {
    debug_assert!(argv.last().is_some_and(|p| p.is_null()));
    debug_assert!(envp.last().is_some_and(|p| p.is_null()));
    let mut master: RawFd = -1;
    // SAFETY: `master` and `size` are valid for the call; forkpty only writes `master`.
    let pid = unsafe { libc::forkpty(&mut master, std::ptr::null_mut(), std::ptr::null(), size) };
    if pid < 0 {
        return Err(std::io::Error::last_os_error());
    }
    if pid == 0 {
        // SAFETY: in the forked child; every pointer was built before the fork
        // and only async-signal-safe functions run until execve.
        unsafe {
            if libc::chdir(cwd.as_ptr()) != 0 {
                child_fail(b"tililix: cannot enter the working directory\r\n", 126);
            }
            libc::execve(program.as_ptr(), argv.as_ptr(), envp.as_ptr());
        }
        child_fail(b"tililix: cannot execute the program\r\n", 127);
    }
    // SAFETY: forkpty returned an open master fd that nothing else owns.
    let master = unsafe { OwnedFd::from_raw_fd(master) };
    set_cloexec(&master)?;
    Ok((master, pid))
}

/// Reports a failure from the forked child and exits without running
/// destructors or `atexit` handlers (the parent's state is not ours).
fn child_fail(message: &[u8], code: libc::c_int) -> ! {
    // SAFETY: write(2) and _exit(2) are async-signal-safe; `message` is static.
    unsafe {
        libc::write(libc::STDERR_FILENO, message.as_ptr().cast(), message.len());
        libc::_exit(code)
    }
}

/// Sets `FD_CLOEXEC` so later children never inherit this master.
fn set_cloexec(fd: &OwnedFd) -> std::io::Result<()> {
    let raw = fd.as_raw_fd();
    // SAFETY: F_GETFD/F_SETFD only read and write the flags of a valid fd.
    let ok = unsafe {
        let flags = libc::fcntl(raw, libc::F_GETFD);
        flags != -1 && libc::fcntl(raw, libc::F_SETFD, flags | libc::FD_CLOEXEC) != -1
    };
    if ok {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}

/// The foreground process group of the terminal whose master is `fd`, or
/// `None` when there is none (e.g. the child exited) or `fd` is not a PTY.
pub(crate) fn foreground_pgrp(fd: std::os::unix::io::BorrowedFd<'_>) -> Option<libc::pid_t> {
    // SAFETY: tcgetpgrp only queries the terminal behind a valid, borrowed fd.
    let pgrp = unsafe { libc::tcgetpgrp(fd.as_raw_fd()) };
    (pgrp > 0).then_some(pgrp)
}

// == writer ==

// == reader / poll / eventfd / sched ==
