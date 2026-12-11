//! What the host agent needs from the system, behind safe functions: the
//! signalfd it reads signals from, the inherited socket it speaks on, the
//! user's login shell (`passwd_login_shell`, `usable_shell`, `preferred_shell`)
//! and `poll`.

use std::ffi::{OsStr, OsString};
use std::os::fd::{AsFd, BorrowedFd, OwnedFd};
use std::os::unix::net::UnixStream;
use std::path::Path;

/// Signals blocked in every thread and read here instead, so they cannot kill
/// the process between two `poll`s.
pub struct SignalFd(OwnedFd);

impl SignalFd {
    /// Blocks `signals` in the calling thread, and so in every thread it spawns
    /// later: call it first in `main`, before any thread exists.
    ///
    /// # Errors
    ///
    /// The `pthread_sigmask` or `signalfd` failure.
    pub fn block(signals: &[i32]) -> std::io::Result<Self> {
        crate::ffi::block_signals_fd(signals).map(Self)
    }

    /// The signal numbers received since the last call (coalesced like any
    /// standard signal); never blocks.
    pub fn read(&self) -> Vec<i32> {
        crate::ffi::read_signals(self.0.as_fd())
    }
}

impl AsFd for SignalFd {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.0.as_fd()
    }
}

/// Adopts the inherited descriptor `raw` as the agent's socket: it must be an
/// open socket, and becomes close-on-exec so no shell inherits it.
///
/// # Errors
///
/// `InvalidInput` for an fd that is negative or not a socket, `EBADF` for one
/// that is not open. Call once per descriptor number.
pub fn socket_from_fd(raw: i32) -> std::io::Result<UnixStream> {
    if raw < 0 {
        return Err(std::io::Error::from(std::io::ErrorKind::InvalidInput));
    }
    crate::ffi::socket_from_raw_fd(raw).map(UnixStream::from)
}

/// Marks every inherited descriptor from 3 up close-on-exec, so no shell the
/// agent starts inherits a stray one from whoever launched it. Call before serving.
///
/// # Errors
///
/// The `close_range` failure, or the `/proc/self/fd` walk's on older kernels.
pub fn cloexec_inherited_fds() -> std::io::Result<()> {
    crate::ffi::cloexec_fds_from(3)
}

/// Waits until at least one of `fds` is readable, hung up or in error; the
/// result is in the order of `fds`.
///
/// # Errors
///
/// The `poll` failure.
pub fn poll_readable(fds: &[BorrowedFd<'_>]) -> std::io::Result<Vec<bool>> {
    crate::ffi::poll_read_ready(fds, -1)
}

/// [`poll_readable`] giving up after `timeout`: every entry is `false` when
/// nothing became ready in time.
///
/// # Errors
///
/// The `poll` failure.
pub fn poll_readable_for(
    fds: &[BorrowedFd<'_>],
    timeout: std::time::Duration,
) -> std::io::Result<Vec<bool>> {
    let millis = i32::try_from(timeout.as_millis()).unwrap_or(i32::MAX);
    crate::ffi::poll_read_ready(fds, millis)
}

/// The login shell in the passwd database when it is a usable absolute executable.
pub fn passwd_login_shell() -> Option<OsString> {
    crate::ffi::passwd_shell().filter(|shell| usable_shell(shell))
}

/// Whether `path` is an absolute path to an executable regular file.
pub fn usable_shell(path: &OsStr) -> bool {
    Path::new(path).is_absolute() && crate::launch::is_executable(Path::new(path))
}

/// [`passwd_login_shell`], else `/bin/sh`.
pub fn preferred_shell() -> OsString {
    passwd_login_shell().unwrap_or_else(|| OsString::from("/bin/sh"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::fd::{AsFd, IntoRawFd};
    use std::os::unix::net::UnixStream;

    #[test]
    fn an_inherited_socket_is_adopted_and_anything_else_refused() {
        let (a, _b) = UnixStream::pair().expect("pair");
        let raw = a.into_raw_fd();
        assert!(socket_from_fd(raw).is_ok());

        let (r, _w) = std::io::pipe().expect("pipe");
        let err = socket_from_fd(r.into_raw_fd()).expect_err("a pipe is not a socket");
        assert_eq!(err.kind(), std::io::ErrorKind::InvalidInput);

        assert!(socket_from_fd(9999).is_err(), "an fd that is not open");
        assert!(socket_from_fd(-1).is_err());
    }

    #[test]
    fn the_preferred_shell_is_always_an_absolute_executable() {
        let shell = preferred_shell();
        assert!(std::path::Path::new(&shell).is_absolute(), "{shell:?}");
        assert!(crate::launch::is_executable(std::path::Path::new(&shell)));
    }

    #[test]
    fn a_passwd_shell_is_never_replaced_by_a_default() {
        // `None` when the passwd entry is missing or unusable; never `/bin/sh` by default.
        if let Some(shell) = passwd_login_shell() {
            assert!(usable_shell(&shell), "{shell:?}");
        }
    }

    #[test]
    fn only_an_absolute_executable_file_is_a_usable_shell() {
        assert!(usable_shell(std::ffi::OsStr::new("/bin/sh")));
        assert!(!usable_shell(std::ffi::OsStr::new("relative")));
        assert!(!usable_shell(std::ffi::OsStr::new("/nonexistent")));
        assert!(
            !usable_shell(std::ffi::OsStr::new("/tmp")),
            "a directory is not a shell"
        );
    }

    #[test]
    fn a_blocked_signal_is_read_from_the_signalfd() {
        // The mask is per thread: run on a thread of its own so no other test sees SIGUSR1 blocked.
        std::thread::spawn(|| {
            let signals = SignalFd::block(&[libc::SIGUSR1]).expect("signalfd");
            assert!(signals.read().is_empty(), "nothing pending yet");
            assert_eq!(crate::ffi::raise_in_thread(libc::SIGUSR1), 0);
            let ready = poll_readable(&[signals.as_fd()]).expect("poll");
            assert_eq!(ready, [true]);
            assert_eq!(signals.read(), [libc::SIGUSR1]);
        })
        .join()
        .expect("thread");
    }

    #[test]
    fn poll_reports_which_descriptors_are_ready() {
        let (a, b) = UnixStream::pair().expect("pair");
        let none = poll_readable_for(&[a.as_fd(), b.as_fd()], std::time::Duration::ZERO);
        assert_eq!(none.expect("poll"), [false, false]);
        std::io::Write::write_all(&mut &a, b"x").expect("write");
        assert_eq!(
            poll_readable(&[a.as_fd(), b.as_fd()]).expect("poll"),
            [false, true]
        );
    }
}
