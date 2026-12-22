//! The crate's raw fork/exec and syscalls — the only place `unsafe` lives.

use std::ffi::CStr;
use std::os::unix::io::{AsRawFd, FromRawFd, OwnedFd};

/// Forks on a fresh PTY of `size`; the child `chdir`s to `cwd` and `execve`s `program`.
///
/// `argv` and `envp` must be NULL-terminated arrays of pointers into C strings
/// the caller keeps alive across the call. Both PTY fds are close-on-exec from
/// the moment they exist (`forkpty` opens them without it, so a child forked
/// by another thread meanwhile kept this PTY's slave open, and its master
/// never saw EOF while that child lived).
///
/// Between fork and exec the child only makes plain system calls (`setsid`,
/// `ioctl`, `dup2`, `sigprocmask`, `setpriority`, `signal`, `chdir`, `execve`, `write`,
/// `_exit`) on memory prepared before the fork: it takes the slave as its
/// controlling terminal and stdio, resets its nice to 0, ignoring a refusal,
/// so a boosted Tililix never boosts its programs, and restores SIGPIPE's
/// default disposition. Should `chdir` or `execve` still fail (the filesystem
/// changed since the caller's checks) the child writes a one-line reason on
/// the PTY and exits 126 or 127.
///
/// Returns the master fd and the child's pid.
pub(crate) fn fork_pty_execve(
    program: &CStr,
    argv: &[*const libc::c_char],
    envp: &[*const libc::c_char],
    cwd: &CStr,
    size: &libc::winsize,
) -> std::io::Result<(OwnedFd, libc::pid_t)> {
    debug_assert!(argv.last().is_some_and(|p| p.is_null()));
    debug_assert!(envp.last().is_some_and(|p| p.is_null()));
    let (master, slave) = open_pty(size)?;
    let slave_raw = slave.as_raw_fd();
    // SAFETY: sigemptyset initialises the set it is given.
    let mut no_signals: libc::sigset_t = unsafe { std::mem::zeroed() };
    unsafe { libc::sigemptyset(&mut no_signals) };
    // SAFETY: fork has no preconditions; the child below only runs async-signal-safe calls.
    let pid = unsafe { libc::fork() };
    if pid < 0 {
        return Err(std::io::Error::last_os_error());
    }
    if pid == 0 {
        // SAFETY: in the forked child; every pointer was built before the fork
        // and only async-signal-safe functions run until execve. Both PTY fds
        // close at execve; the dup2 copies on 0-2 do not inherit close-on-exec.
        unsafe {
            if libc::setsid() < 0
                || libc::ioctl(slave_raw, libc::TIOCSCTTY, 0) < 0
                || libc::dup2(slave_raw, libc::STDIN_FILENO) < 0
                || libc::dup2(slave_raw, libc::STDOUT_FILENO) < 0
                || libc::dup2(slave_raw, libc::STDERR_FILENO) < 0
            {
                libc::_exit(126);
            }
            // The agent blocks signals to read them from a signalfd, and execve
            // keeps the blocked mask: a shell must start with none blocked.
            libc::sigprocmask(libc::SIG_SETMASK, &no_signals, std::ptr::null_mut());
            // A boosted parent (rtkit, renice, ananicy) must not hand a
            // negative nice to the shell. Raising nice back to 0 needs no
            // privilege; from a positive nice it fails with EPERM and the
            // child keeps it. A plain syscall: no allocation, no lock.
            libc::setpriority(libc::PRIO_PROCESS, 0, 0);
            // Rust ignores SIGPIPE and execve keeps ignored signals: without
            // this, `yes | head -1` reports "Broken pipe" instead of dying quietly.
            libc::signal(libc::SIGPIPE, libc::SIG_DFL);
            if libc::chdir(cwd.as_ptr()) != 0 {
                child_fail(b"tililix: cannot enter the working directory\r\n", 126);
            }
            libc::execve(program.as_ptr(), argv.as_ptr(), envp.as_ptr());
        }
        child_fail(b"tililix: cannot execute the program\r\n", 127);
    }
    drop(slave);
    Ok((master, pid))
}

/// A new PTY pair of `size`, both fds close-on-exec from creation; the slave
/// is not the caller's controlling terminal. Needs Linux 4.13 (`TIOCGPTPEER`).
pub(crate) fn open_pty(size: &libc::winsize) -> std::io::Result<(OwnedFd, OwnedFd)> {
    let flags = libc::O_RDWR | libc::O_NOCTTY | libc::O_CLOEXEC;
    // SAFETY: posix_openpt takes no pointers.
    let raw = unsafe { libc::posix_openpt(flags) };
    if raw < 0 {
        return Err(std::io::Error::last_os_error());
    }
    // SAFETY: posix_openpt just returned this fd and nothing else owns it.
    let master = unsafe { OwnedFd::from_raw_fd(raw) };
    // SAFETY: grantpt/unlockpt/ioctl only act on the valid master fd; `size` is valid for the call.
    let slave = unsafe {
        if libc::grantpt(raw) != 0 || libc::unlockpt(raw) != 0 {
            return Err(std::io::Error::last_os_error());
        }
        let slave = libc::ioctl(raw, libc::TIOCGPTPEER, flags);
        if slave < 0 {
            return Err(std::io::Error::last_os_error());
        }
        let slave = OwnedFd::from_raw_fd(slave);
        if libc::ioctl(slave.as_raw_fd(), libc::TIOCSWINSZ, size) != 0 {
            return Err(std::io::Error::last_os_error());
        }
        slave
    };
    Ok((master, slave))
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

// == child process ==

/// Sets the window size of the terminal behind `fd` (`TIOCSWINSZ`).
pub(crate) fn set_window_size(
    fd: std::os::unix::io::BorrowedFd<'_>,
    size: &libc::winsize,
) -> std::io::Result<()> {
    // SAFETY: TIOCSWINSZ reads one `winsize`, valid for the call; `fd` is open for the borrow.
    let rc = unsafe { libc::ioctl(fd.as_raw_fd(), libc::TIOCSWINSZ, size) };
    if rc == -1 {
        Err(std::io::Error::last_os_error())
    } else {
        Ok(())
    }
}

/// `waitpid(pid, flags)`: the pid it returned (0 for `WNOHANG` and a running
/// child) and the raw wait status.
pub(crate) fn waitpid(
    pid: libc::pid_t,
    flags: libc::c_int,
) -> std::io::Result<(libc::pid_t, libc::c_int)> {
    let mut status: libc::c_int = 0;
    // SAFETY: `status` is a valid, writable out pointer for the call.
    let rc = unsafe { libc::waitpid(pid, &mut status, flags) };
    if rc == -1 {
        Err(std::io::Error::last_os_error())
    } else {
        Ok((rc, status))
    }
}

/// Sends `signal` to `pid` (0 only probes that it exists).
pub(crate) fn kill(pid: libc::pid_t, signal: libc::c_int) -> std::io::Result<()> {
    // SAFETY: kill takes no pointers.
    if unsafe { libc::kill(pid, signal) } == -1 {
        Err(std::io::Error::last_os_error())
    } else {
        Ok(())
    }
}

#[cfg(test)]
mod open_pty_tests {
    use super::*;

    fn cloexec(fd: &OwnedFd) -> bool {
        // SAFETY: F_GETFD only reads the flags of a valid fd.
        let flags = unsafe { libc::fcntl(fd.as_raw_fd(), libc::F_GETFD) };
        flags != -1 && flags & libc::FD_CLOEXEC != 0
    }

    #[test]
    fn both_ends_are_close_on_exec_and_sized() {
        let size = libc::winsize {
            ws_row: 43,
            ws_col: 132,
            ws_xpixel: 0,
            ws_ypixel: 0,
        };
        let (master, slave) = open_pty(&size).expect("a PTY pair");
        assert!(cloexec(&master), "the master is inheritable");
        assert!(cloexec(&slave), "the slave is inheritable");
        let mut got = libc::winsize {
            ws_row: 0,
            ws_col: 0,
            ws_xpixel: 0,
            ws_ypixel: 0,
        };
        // SAFETY: TIOCGWINSZ writes only `got`, on a valid fd.
        assert_eq!(
            unsafe { libc::ioctl(master.as_raw_fd(), libc::TIOCGWINSZ, &mut got) },
            0
        );
        assert_eq!((got.ws_row, got.ws_col), (43, 132));
    }
}

#[cfg(test)]
/// `cat` as an absolute path from `PATH` (NixOS has no `/bin/cat`).
fn cat_path() -> std::ffi::CString {
    let path = std::env::var_os("PATH").unwrap_or_default();
    let found = std::env::split_paths(&path)
        .map(|d| d.join("cat"))
        .find(|p| p.is_file())
        .unwrap_or_else(|| "/bin/cat".into());
    std::ffi::CString::new(found.into_os_string().into_encoded_bytes()).expect("no NUL")
}

#[cfg(test)]
mod child_priority_tests {
    use super::*;
    use std::io::Read;

    /// Whether this process may lower a nice value back to 0: root, or an
    /// RLIMIT_NICE soft limit of at least 20 (the ceiling is 20 − limit).
    fn may_lower_nice_to_zero() -> bool {
        let mut limit = libc::rlimit {
            rlim_cur: 0,
            rlim_max: 0,
        };
        // SAFETY: getrlimit writes only `limit`; geteuid has no preconditions.
        let (ok, euid) = unsafe {
            (
                libc::getrlimit(libc::RLIMIT_NICE, &mut limit) == 0,
                libc::geteuid(),
            )
        };
        euid == 0 || (ok && limit.rlim_cur >= 20)
    }

    /// This thread's current nice. `getpriority` can return -1 as a value, so errno is cleared and
    /// checked.
    fn own_nice() -> i32 {
        // SAFETY: reads this thread's nice; errno is thread-local.
        unsafe {
            *libc::__errno_location() = 0;
            let nice = libc::getpriority(libc::PRIO_PROCESS, libc::gettid() as libc::id_t);
            assert_eq!(*libc::__errno_location(), 0, "reading this thread's nice");
            nice
        }
    }

    /// Forks `cat /proc/self/stat` from a thread raised to nice +5, or kept at the nice the test
    /// runs under when that is already higher (a suite run under `nice -n 19` cannot go down to
    /// 5), and returns that nice with the child's (field 19 of its stat line).
    fn child_nice_from_a_reniced_thread() -> (i32, i32) {
        std::thread::spawn(|| {
            let target = own_nice().max(5);
            // SAFETY: raises this thread's own nice, which needs no privilege.
            let rc = unsafe {
                libc::setpriority(libc::PRIO_PROCESS, libc::gettid() as libc::id_t, target)
            };
            assert_eq!(rc, 0, "setting this thread's nice to {target}");
            let argv = [
                c"cat".as_ptr(),
                c"/proc/self/stat".as_ptr(),
                std::ptr::null(),
            ];
            let envp = [std::ptr::null()];
            let size = libc::winsize {
                ws_row: 24,
                ws_col: 400,
                ws_xpixel: 0,
                ws_ypixel: 0,
            };
            let (master, pid) = fork_pty_execve(&super::cat_path(), &argv, &envp, c"/", &size)
                .expect("fork the child");
            let mut file = std::fs::File::from(master);
            let mut out = Vec::new();
            let mut buf = [0u8; 4096];
            loop {
                match file.read(&mut buf) {
                    Ok(0) => break,
                    Ok(n) => out.extend_from_slice(&buf[..n]),
                    Err(e) if e.raw_os_error() == Some(libc::EIO) => break,
                    Err(e) => panic!("reading the child's output: {e}"),
                }
            }
            let mut status = 0;
            // SAFETY: `pid` is this thread's own child; waitpid only writes `status`.
            unsafe { libc::waitpid(pid, &mut status, 0) };
            let text = String::from_utf8_lossy(&out).into_owned();
            let after_comm = &text[text.rfind(')').expect("a stat line has a comm field") + 1..];
            let child = after_comm
                .split_whitespace()
                .nth(16)
                .expect("a stat line has a nice field")
                .parse()
                .expect("nice is an integer");
            (target, child)
        })
        .join()
        .expect("the probe thread")
    }

    /// The reset is ignored when it fails (EPERM from a positive nice
    /// without CAP_SYS_NICE): spawning still works and the child keeps its parent's nice,
    /// as in any terminal. Where lowering is allowed, the child starts at 0. The parent's nice
    /// is 5, or higher when the suite itself runs at a higher nice.
    #[test]
    fn spawning_survives_a_refused_reset_and_resets_where_allowed() {
        let (parent, child) = child_nice_from_a_reniced_thread();
        assert!(parent >= 5, "the probe thread must run at a positive nice");
        let expected = if may_lower_nice_to_zero() { 0 } else { parent };
        assert_eq!(child, expected, "parent nice {parent}");
    }
}

#[cfg(test)]
mod child_signal_tests {
    use super::*;
    use std::io::Read;

    /// Runs `/bin/cat /proc/self/status` on a fresh PTY and returns its output.
    fn child_status() -> String {
        let argv = [
            c"cat".as_ptr(),
            c"/proc/self/status".as_ptr(),
            std::ptr::null(),
        ];
        let envp = [std::ptr::null()];
        let size = libc::winsize {
            ws_row: 24,
            ws_col: 400,
            ws_xpixel: 0,
            ws_ypixel: 0,
        };
        let (master, pid) =
            fork_pty_execve(&super::cat_path(), &argv, &envp, c"/", &size).expect("fork the child");
        let mut file = std::fs::File::from(master);
        let mut out = Vec::new();
        let mut buf = [0u8; 4096];
        loop {
            match file.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => out.extend_from_slice(&buf[..n]),
                Err(e) if e.raw_os_error() == Some(libc::EIO) => break,
                Err(e) => panic!("reading the child's output: {e}"),
            }
        }
        let mut status = 0;
        // SAFETY: `pid` is this test's own child; waitpid only writes `status`.
        unsafe { libc::waitpid(pid, &mut status, 0) };
        String::from_utf8_lossy(&out).into_owned()
    }

    /// Rust ignores SIGPIPE and execve keeps ignored signals: without the
    /// reset, `yes | head -1` in a pane printed "Broken pipe".
    #[test]
    fn the_child_does_not_ignore_sigpipe() {
        let status = child_status();
        let mask = status
            .lines()
            .find_map(|l| l.strip_prefix("SigIgn:"))
            .expect("a SigIgn line");
        let mask = u64::from_str_radix(mask.trim(), 16).expect("a hex mask");
        assert_eq!(mask & (1 << (libc::SIGPIPE - 1)), 0, "SIGPIPE is ignored");
    }

    /// The agent blocks signals to read them from a signalfd; the shell must not inherit that.
    #[test]
    fn the_child_starts_with_no_blocked_signals() {
        // SAFETY: the set is initialised by sigemptyset/sigaddset before use; only this
        // thread's mask changes, and it is restored before the test ends.
        let mut old: libc::sigset_t = unsafe { std::mem::zeroed() };
        unsafe {
            let mut set: libc::sigset_t = std::mem::zeroed();
            libc::sigemptyset(&mut set);
            libc::sigaddset(&mut set, libc::SIGUSR2);
            libc::pthread_sigmask(libc::SIG_BLOCK, &set, &mut old);
        }
        let status = child_status();
        // SAFETY: `old` was filled by the call above.
        unsafe { libc::pthread_sigmask(libc::SIG_SETMASK, &old, std::ptr::null_mut()) };
        let blocked = status
            .lines()
            .find_map(|l| l.strip_prefix("SigBlk:"))
            .expect("a SigBlk line");
        let blocked = u64::from_str_radix(blocked.trim(), 16).expect("a hex mask");
        assert_eq!(
            blocked, 0,
            "the child inherited blocked signals: {blocked:x}"
        );
    }
}

/// The foreground process group of the terminal whose master is `fd`, or
/// `None` when there is none (e.g. the child exited) or `fd` is not a PTY.
pub(crate) fn foreground_pgrp(fd: std::os::unix::io::BorrowedFd<'_>) -> Option<libc::pid_t> {
    // SAFETY: tcgetpgrp only queries the terminal behind a valid, borrowed fd.
    let pgrp = unsafe { libc::tcgetpgrp(fd.as_raw_fd()) };
    (pgrp > 0).then_some(pgrp)
}

// == descriptor passing ==

/// What one `recv_with_fds` call returned.
pub(crate) struct Received {
    /// Bytes written to the buffer; 0 means the peer closed the stream.
    pub len: usize,
    /// The kernel dropped descriptors that did not fit the control buffer.
    pub truncated: bool,
}

/// `sendmsg(2)` of `data` with `fds` attached as one `SCM_RIGHTS` message (none
/// attached when `fds` is empty). Returns the bytes accepted, which may be
/// fewer than `data.len()`; EINTR is retried and `SIGPIPE` is suppressed.
pub(crate) fn send_with_fds(
    sock: std::os::unix::io::BorrowedFd<'_>,
    data: &[u8],
    fds: &[std::os::unix::io::BorrowedFd<'_>],
) -> std::io::Result<usize> {
    let fd_bytes = fds.len() * std::mem::size_of::<std::os::unix::io::RawFd>();
    // SAFETY: CMSG_SPACE is pure arithmetic on its argument.
    let space = unsafe { libc::CMSG_SPACE(fd_bytes as u32) } as usize;
    // u64 words keep the control buffer aligned for `cmsghdr`.
    let mut control = vec![0u64; space.div_ceil(8)];
    let mut iov = libc::iovec {
        iov_base: data.as_ptr().cast_mut().cast(),
        iov_len: data.len(),
    };
    // SAFETY: a zeroed msghdr is a valid "empty" message; every field used is set below.
    let mut msg: libc::msghdr = unsafe { std::mem::zeroed() };
    msg.msg_iov = &mut iov;
    msg.msg_iovlen = 1;
    if !fds.is_empty() {
        msg.msg_control = control.as_mut_ptr().cast();
        msg.msg_controllen = space as _;
        // SAFETY: `msg_control` holds `space` aligned bytes, enough for one
        // header carrying `fds.len()` descriptors, so FIRSTHDR is non-null and
        // CMSG_DATA has room for every write below.
        unsafe {
            let cmsg = libc::CMSG_FIRSTHDR(&msg);
            (*cmsg).cmsg_level = libc::SOL_SOCKET;
            (*cmsg).cmsg_type = libc::SCM_RIGHTS;
            (*cmsg).cmsg_len = libc::CMSG_LEN(fd_bytes as u32) as _;
            let dst = libc::CMSG_DATA(cmsg).cast::<std::os::unix::io::RawFd>();
            for (i, fd) in fds.iter().enumerate() {
                dst.add(i).write_unaligned(fd.as_raw_fd());
            }
        }
    }
    loop {
        // SAFETY: `msg` points at `iov` (valid for `data`) and `control`, all alive for the call.
        let n = unsafe { libc::sendmsg(sock.as_raw_fd(), &msg, libc::MSG_NOSIGNAL) };
        if n >= 0 {
            return Ok(n.unsigned_abs());
        }
        let err = std::io::Error::last_os_error();
        if err.kind() != std::io::ErrorKind::Interrupted {
            return Err(err);
        }
    }
}

/// `recvmsg(2)` into `buf`; every descriptor received (close-on-exec) is
/// appended to `fds`, so the caller owns and closes them whatever it decides.
/// EINTR is retried; a read timeout surfaces as `WouldBlock`.
pub(crate) fn recv_with_fds(
    sock: std::os::unix::io::BorrowedFd<'_>,
    buf: &mut [u8],
    fds: &mut Vec<OwnedFd>,
) -> std::io::Result<Received> {
    // 256 bytes hold some 60 descriptors; more set MSG_CTRUNC and are refused upstream.
    let mut control = [0u64; 32];
    let mut iov = libc::iovec {
        iov_base: buf.as_mut_ptr().cast(),
        iov_len: buf.len(),
    };
    // SAFETY: a zeroed msghdr is a valid "empty" message; every field used is set below.
    let mut msg: libc::msghdr = unsafe { std::mem::zeroed() };
    msg.msg_iov = &mut iov;
    msg.msg_iovlen = 1;
    msg.msg_control = control.as_mut_ptr().cast();
    msg.msg_controllen = std::mem::size_of_val(&control) as _;
    let n = loop {
        // SAFETY: `msg` points at `iov` (valid for `buf`) and `control`, alive for the call.
        let n = unsafe { libc::recvmsg(sock.as_raw_fd(), &mut msg, libc::MSG_CMSG_CLOEXEC) };
        if n >= 0 {
            break n.unsigned_abs();
        }
        let err = std::io::Error::last_os_error();
        if err.kind() != std::io::ErrorKind::Interrupted {
            return Err(err);
        }
    };
    // SAFETY: the kernel filled `control` with well-formed headers within
    // `msg_controllen`; each SCM_RIGHTS payload is a whole number of fresh
    // descriptors that nothing else owns, so wrapping them in OwnedFd is sound.
    unsafe {
        let mut cmsg = libc::CMSG_FIRSTHDR(&msg);
        while !cmsg.is_null() {
            if (*cmsg).cmsg_level == libc::SOL_SOCKET && (*cmsg).cmsg_type == libc::SCM_RIGHTS {
                let data_len = (*cmsg).cmsg_len as usize - libc::CMSG_LEN(0) as usize;
                let count = data_len / std::mem::size_of::<std::os::unix::io::RawFd>();
                let data = libc::CMSG_DATA(cmsg).cast::<std::os::unix::io::RawFd>();
                for i in 0..count {
                    fds.push(OwnedFd::from_raw_fd(data.add(i).read_unaligned()));
                }
            }
            cmsg = libc::CMSG_NXTHDR(&msg, cmsg);
        }
    }
    Ok(Received {
        len: n,
        truncated: msg.msg_flags & libc::MSG_CTRUNC != 0,
    })
}

/// Whether `fd` is the master side of a PTY: only a master answers `TIOCGPTN`.
pub(crate) fn is_pty_master(fd: std::os::unix::io::BorrowedFd<'_>) -> bool {
    let mut index: libc::c_uint = 0;
    // SAFETY: TIOCGPTN writes one c_uint to the pointer, valid for the call; `fd` is open for the borrow.
    unsafe { libc::ioctl(fd.as_raw_fd(), libc::TIOCGPTN, &mut index) == 0 }
}

/// Adopts the descriptor numbered `raw`, inherited from the parent, if it is an
/// open socket; marks it close-on-exec so no child inherits it.
///
/// Call at most once per number: the returned `OwnedFd` closes it on drop.
pub(crate) fn socket_from_raw_fd(raw: std::os::unix::io::RawFd) -> std::io::Result<OwnedFd> {
    // SAFETY: a zeroed stat is a valid out buffer; fstat only writes it.
    let mut st: libc::stat = unsafe { std::mem::zeroed() };
    // SAFETY: fstat on any integer is safe; an invalid fd just fails with EBADF.
    if unsafe { libc::fstat(raw, &mut st) } != 0 {
        return Err(std::io::Error::last_os_error());
    }
    if st.st_mode & libc::S_IFMT != libc::S_IFSOCK {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "not a socket",
        ));
    }
    // SAFETY: fstat succeeded, so `raw` is open; the caller hands over its ownership.
    let fd = unsafe { OwnedFd::from_raw_fd(raw) };
    // SAFETY: F_SETFD only changes the descriptor flags of an open fd.
    if unsafe { libc::fcntl(fd.as_raw_fd(), libc::F_SETFD, libc::FD_CLOEXEC) } != 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(fd)
}

/// `close_range(2)` flag: mark the range close-on-exec instead of closing it.
const CLOSE_RANGE_CLOEXEC: libc::c_uint = 4;

/// Marks every open descriptor `>= first` close-on-exec: one `close_range`
/// call, or a walk of `/proc/self/fd` on kernels older than 5.11.
pub(crate) fn cloexec_fds_from(first: u32) -> std::io::Result<()> {
    // SAFETY: close_range takes no pointers; with CLOEXEC it closes nothing.
    let done = unsafe {
        libc::syscall(
            libc::SYS_close_range,
            libc::c_uint::from(first),
            libc::c_uint::MAX,
            CLOSE_RANGE_CLOEXEC,
        )
    };
    if done == 0 {
        return Ok(());
    }
    let err = std::io::Error::last_os_error();
    match err.raw_os_error() {
        Some(libc::ENOSYS | libc::EINVAL | libc::EPERM) => cloexec_fds_from_proc(first),
        _ => Err(err),
    }
}

/// [`cloexec_fds_from`] without `close_range`: lists `/proc/self/fd` first, so
/// the directory's own descriptor is only marked, never raced.
pub(crate) fn cloexec_fds_from_proc(first: u32) -> std::io::Result<()> {
    let mut open = Vec::new();
    for entry in std::fs::read_dir("/proc/self/fd")? {
        let name = entry?.file_name();
        if let Some(fd) = name.to_str().and_then(|n| n.parse::<u32>().ok()) {
            if fd >= first {
                open.push(fd);
            }
        }
    }
    for fd in open {
        let Ok(raw) = libc::c_int::try_from(fd) else {
            continue;
        };
        // SAFETY: F_GETFD/F_SETFD only touch the flags; a closed fd fails with EBADF.
        unsafe {
            let flags = libc::fcntl(raw, libc::F_GETFD);
            if flags != -1 {
                libc::fcntl(raw, libc::F_SETFD, flags | libc::FD_CLOEXEC);
            }
        }
    }
    Ok(())
}

/// Blocks `signals` in the calling thread (and every thread it creates later)
/// and returns a non-blocking, close-on-exec signalfd that receives them.
pub(crate) fn block_signals_fd(signals: &[libc::c_int]) -> std::io::Result<OwnedFd> {
    // SAFETY: the set is initialised by sigemptyset before use and only read afterwards.
    let mut set: libc::sigset_t = unsafe { std::mem::zeroed() };
    unsafe {
        libc::sigemptyset(&mut set);
        for &signo in signals {
            libc::sigaddset(&mut set, signo);
        }
    }
    // SAFETY: `set` is initialised and valid for both calls.
    let rc = unsafe { libc::pthread_sigmask(libc::SIG_BLOCK, &set, std::ptr::null_mut()) };
    if rc != 0 {
        return Err(std::io::Error::from_raw_os_error(rc));
    }
    // SAFETY: signalfd(-1, ..) creates a fresh descriptor, which nothing else owns.
    let fd = unsafe { libc::signalfd(-1, &set, libc::SFD_NONBLOCK | libc::SFD_CLOEXEC) };
    if fd < 0 {
        return Err(std::io::Error::last_os_error());
    }
    // SAFETY: `fd` was just returned by signalfd and is owned by no one else.
    Ok(unsafe { OwnedFd::from_raw_fd(fd) })
}

/// Drains the signal numbers pending on a signalfd.
pub(crate) fn read_signals(fd: std::os::unix::io::BorrowedFd<'_>) -> Vec<libc::c_int> {
    let mut found = Vec::new();
    loop {
        // SAFETY: a zeroed siginfo is a valid out buffer for read(2).
        let mut info: libc::signalfd_siginfo = unsafe { std::mem::zeroed() };
        let size = std::mem::size_of::<libc::signalfd_siginfo>();
        // SAFETY: `info` is valid for `size` writable bytes; `fd` is open for the call.
        let n = unsafe { libc::read(fd.as_raw_fd(), (&raw mut info).cast(), size) };
        if n != size as isize {
            return found;
        }
        found.push(info.ssi_signo as libc::c_int);
    }
}

/// poll(2) on `fds` for readability, waiting `timeout_ms` (negative: forever);
/// the result says which are ready (readable, hung up or in error). EINTR is retried.
pub(crate) fn poll_read_ready(
    fds: &[std::os::unix::io::BorrowedFd<'_>],
    timeout_ms: libc::c_int,
) -> std::io::Result<Vec<bool>> {
    let mut polls: Vec<libc::pollfd> = fds
        .iter()
        .map(|fd| libc::pollfd {
            fd: fd.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        })
        .collect();
    loop {
        // SAFETY: `polls` holds `polls.len()` initialised pollfd entries for the call.
        let rc = unsafe { libc::poll(polls.as_mut_ptr(), polls.len() as libc::nfds_t, timeout_ms) };
        if rc >= 0 {
            break;
        }
        let err = std::io::Error::last_os_error();
        if err.kind() != std::io::ErrorKind::Interrupted {
            return Err(err);
        }
    }
    Ok(polls.iter().map(|p| p.revents != 0).collect())
}

/// The calling user's login shell from the passwd database (`getpwuid_r`).
/// A static musl build reads `/etc/passwd` only, never NSS.
pub(crate) fn passwd_shell() -> Option<std::ffi::OsString> {
    use std::os::unix::ffi::OsStringExt;
    let mut buf = vec![0 as libc::c_char; 4096];
    // SAFETY: a zeroed passwd is a valid out buffer; getpwuid_r fills it.
    let mut pwd: libc::passwd = unsafe { std::mem::zeroed() };
    let mut found: *mut libc::passwd = std::ptr::null_mut();
    loop {
        // SAFETY: `pwd`, `buf` and `found` are valid for the call; `buf.len()` is its true size.
        let rc = unsafe {
            libc::getpwuid_r(
                libc::getuid(),
                &mut pwd,
                buf.as_mut_ptr(),
                buf.len(),
                &mut found,
            )
        };
        if rc == libc::ERANGE && buf.len() < (1 << 16) {
            buf.resize(buf.len() * 2, 0);
            continue;
        }
        if rc != 0 || found.is_null() || pwd.pw_shell.is_null() {
            return None;
        }
        break;
    }
    // SAFETY: on success `pw_shell` points at a NUL-terminated string inside `buf`, which is alive.
    let shell = unsafe { CStr::from_ptr(pwd.pw_shell) }.to_bytes();
    (!shell.is_empty()).then(|| std::ffi::OsString::from_vec(shell.to_vec()))
}

/// Signals the calling thread; the signalfd tests use it with the signal blocked.
#[cfg(test)]
pub(crate) fn raise_in_thread(signo: libc::c_int) -> libc::c_int {
    // SAFETY: raise delivers the signal to the calling thread only.
    unsafe { libc::raise(signo) }
}

// == writer ==

/// Sets `O_NONBLOCK` on the open file description behind `fd`, which every
/// dup of it shares.
pub(crate) fn set_nonblocking(fd: std::os::unix::io::BorrowedFd<'_>) -> std::io::Result<()> {
    let raw = fd.as_raw_fd();
    // SAFETY: F_GETFL/F_SETFL only read and write the status flags of a valid, borrowed fd.
    let ok = unsafe {
        let flags = libc::fcntl(raw, libc::F_GETFL);
        flags != -1 && libc::fcntl(raw, libc::F_SETFL, flags | libc::O_NONBLOCK) != -1
    };
    if ok {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}

/// One `write(2)` of `buf` on a non-blocking `fd`, retried on `EINTR`.
///
/// `Ok(Some(n))`: the kernel took the first `n` bytes, possibly fewer than
/// `buf.len()`. `Ok(None)`: `EAGAIN`, nothing taken. Any other error (`EIO`,
/// `EPIPE`: the reading side is gone) is returned.
pub(crate) fn write_nonblocking(
    fd: std::os::unix::io::BorrowedFd<'_>,
    buf: &[u8],
) -> std::io::Result<Option<usize>> {
    loop {
        // SAFETY: `buf` is valid for `buf.len()` bytes and `fd` is open for the borrow.
        let n = unsafe { libc::write(fd.as_raw_fd(), buf.as_ptr().cast(), buf.len()) };
        if n >= 0 {
            return Ok(Some(n as usize));
        }
        let err = std::io::Error::last_os_error();
        match err.kind() {
            std::io::ErrorKind::Interrupted => continue,
            std::io::ErrorKind::WouldBlock => return Ok(None),
            _ => return Err(err),
        }
    }
}

/// Test helper: sets a pipe's kernel buffer to `bytes` (rounded up to a
/// page), so tests reach the point where the kernel pushes back exactly.
#[cfg(test)]
pub(crate) fn set_pipe_size(
    fd: std::os::unix::io::BorrowedFd<'_>,
    bytes: usize,
) -> std::io::Result<usize> {
    // SAFETY: F_SETPIPE_SZ only resizes the buffer of a valid, borrowed pipe fd.
    let n = unsafe { libc::fcntl(fd.as_raw_fd(), libc::F_SETPIPE_SZ, bytes as libc::c_int) };
    if n < 0 {
        Err(std::io::Error::last_os_error())
    } else {
        Ok(n as usize)
    }
}

// == reader / poll / eventfd / sched ==

/// A new eventfd with counter 0, non-blocking and close-on-exec.
pub(crate) fn eventfd() -> std::io::Result<OwnedFd> {
    // SAFETY: eventfd takes no pointers.
    let fd = unsafe { libc::eventfd(0, libc::EFD_NONBLOCK | libc::EFD_CLOEXEC) };
    if fd < 0 {
        return Err(std::io::Error::last_os_error());
    }
    // SAFETY: eventfd just returned this fd and nothing else owns it.
    Ok(unsafe { OwnedFd::from_raw_fd(fd) })
}

/// One read(2) into `buf`; EINTR is returned, not retried.
pub(crate) fn read(
    fd: std::os::unix::io::BorrowedFd<'_>,
    buf: &mut [u8],
) -> std::io::Result<usize> {
    // SAFETY: `buf` is valid for `buf.len()` writable bytes; `fd` is open for the call.
    let n = unsafe { libc::read(fd.as_raw_fd(), buf.as_mut_ptr().cast(), buf.len()) };
    if n < 0 {
        Err(std::io::Error::last_os_error())
    } else {
        Ok(n.unsigned_abs())
    }
}

/// poll(2) on `fds` with no timeout; EINTR retried. Fills each `revents`.
pub(crate) fn poll_forever(fds: &mut [libc::pollfd]) -> std::io::Result<()> {
    loop {
        // SAFETY: `fds` points at `fds.len()` initialised pollfd entries for the call.
        let rc = unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, -1) };
        if rc >= 0 {
            return Ok(());
        }
        let err = std::io::Error::last_os_error();
        if err.kind() != std::io::ErrorKind::Interrupted {
            return Err(err);
        }
    }
}

/// The calling thread's kernel id.
pub(crate) fn gettid() -> libc::pid_t {
    // SAFETY: gettid has no arguments and cannot fail.
    unsafe { libc::gettid() }
}

/// Sets the calling thread's nice (setpriority on its tid: Linux nice is per thread).
pub(crate) fn set_thread_nice(nice: libc::c_int) -> std::io::Result<()> {
    let tid = gettid();
    // SAFETY: setpriority only reads its integer arguments.
    let rc = unsafe { libc::setpriority(libc::PRIO_PROCESS, tid.unsigned_abs(), nice) };
    if rc == 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}

#[cfg(test)]
mod writer_tests {
    use std::io::Read;
    use std::os::unix::io::{AsFd, OwnedFd};

    /// A one-page pipe whose write end is non-blocking; the read end blocks.
    fn pipe() -> (std::io::PipeReader, OwnedFd) {
        let (reader, writer) = std::io::pipe().expect("pipe");
        let writer = OwnedFd::from(writer);
        super::set_nonblocking(writer.as_fd()).expect("O_NONBLOCK");
        assert_eq!(
            super::set_pipe_size(writer.as_fd(), 4096).expect("F_SETPIPE_SZ"),
            4096
        );
        (reader, writer)
    }

    #[test]
    fn bytes_written_reach_the_reader() {
        let (mut reader, writer) = pipe();
        assert_eq!(
            super::write_nonblocking(writer.as_fd(), b"hello").expect("write"),
            Some(5)
        );
        let mut buf = [0u8; 5];
        reader.read_exact(&mut buf).expect("read");
        assert_eq!(&buf, b"hello");
    }

    /// A full buffer is `Ok(None)`, not an error; a large write is taken in part.
    #[test]
    fn a_full_pipe_takes_part_then_reports_would_block() {
        let (_reader, writer) = pipe();
        let big = [b'x'; 10_000];
        assert_eq!(
            super::write_nonblocking(writer.as_fd(), &big).expect("write"),
            Some(4096)
        );
        assert_eq!(
            super::write_nonblocking(writer.as_fd(), b"y").expect("no error"),
            None
        );
    }

    /// No reader left: the hard error comes back (EPIPE here, EIO on a PTY).
    #[test]
    fn a_closed_reader_is_an_error() {
        let (reader, writer) = pipe();
        drop(reader);
        // A child another test forked a moment ago still holds a copy of the read end until
        // its `execve` closes it, so the error can lag the drop: wait for it.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        let err = loop {
            match super::write_nonblocking(writer.as_fd(), b"x") {
                Err(err) => break err,
                Ok(_) => {
                    assert!(
                        std::time::Instant::now() < deadline,
                        "a write with no reader never failed"
                    );
                    std::thread::sleep(std::time::Duration::from_millis(1));
                }
            }
        };
        assert_eq!(err.raw_os_error(), Some(libc::EPIPE));
    }
}

/// CPU time of the calling thread. `CLOCK_THREAD_CPUTIME_ID` cannot fail on
/// Linux; if it ever did, zero is returned rather than a wall-clock substitute.
pub(crate) fn thread_cpu_time() -> std::time::Duration {
    let mut ts = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: `ts` is a valid, writable timespec for the duration of the call.
    let rc = unsafe { libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, &mut ts) };
    if rc != 0 {
        return std::time::Duration::ZERO;
    }
    let secs = u64::try_from(ts.tv_sec).unwrap_or(0);
    let nanos = u32::try_from(ts.tv_nsec).unwrap_or(0);
    std::time::Duration::new(secs, nanos)
}

/// Asks glibc to return freed heap memory to the system.
///
/// Freed history pages stay resident in glibc's free lists (the heap cannot
/// shrink past a live allocation), so after a clear the process keeps the old
/// history's memory. This releases it, at a cost of about 60 ms for a few
/// hundred MB and a brief hold of the allocator's arena locks: call it off
/// the UI thread, and rarely. A no-op where the allocator is not glibc.
pub fn trim_heap() {
    #[cfg(target_env = "gnu")]
    // SAFETY: `malloc_trim` takes no pointers and is safe to call from any thread.
    unsafe {
        libc::malloc_trim(0);
    }
}

#[cfg(test)]
mod cloexec_tests {
    use super::*;
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};

    /// A pipe end duplicated to a number `>= 200`, left inheritable.
    fn inheritable_high_fd() -> OwnedFd {
        let (r, _w) = std::io::pipe().expect("pipe");
        // SAFETY: F_DUPFD returns a new fd (without CLOEXEC) that we own.
        let raw = unsafe { libc::fcntl(r.as_raw_fd(), libc::F_DUPFD, 200) };
        assert!(raw >= 200, "no descriptor at 200 or above");
        // SAFETY: `raw` is a fresh descriptor nobody else owns.
        unsafe { OwnedFd::from_raw_fd(raw) }
    }

    fn cloexec(fd: &OwnedFd) -> bool {
        // SAFETY: F_GETFD only reads the flags of a valid fd.
        let flags = unsafe { libc::fcntl(fd.as_raw_fd(), libc::F_GETFD) };
        flags != -1 && flags & libc::FD_CLOEXEC != 0
    }

    #[test]
    fn an_inheritable_descriptor_becomes_close_on_exec() {
        let fd = inheritable_high_fd();
        assert!(!cloexec(&fd), "the helper must start inheritable");
        let first = u32::try_from(fd.as_raw_fd()).expect("positive");
        cloexec_fds_from(first).expect("close_range or fallback");
        assert!(cloexec(&fd));
    }

    #[test]
    fn the_proc_walk_marks_descriptors_too() {
        let fd = inheritable_high_fd();
        let first = u32::try_from(fd.as_raw_fd()).expect("positive");
        cloexec_fds_from_proc(first).expect("proc walk");
        assert!(cloexec(&fd));
    }
}
