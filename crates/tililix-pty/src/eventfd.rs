//! The parse thread's wake-up line: the owner signals it to stop the thread, and
//! the `PtyWriter` signals it when its queue becomes non-empty, so poll adds POLLOUT.

use std::fs::File;
use std::io::{ErrorKind, Read, Write};
use std::os::fd::{AsFd, BorrowedFd};

use crate::PtyError;

/// A non-blocking, close-on-exec eventfd. Signals add up until one `reset` clears them.
#[derive(Debug)]
pub struct EventFd {
    file: File,
}

impl EventFd {
    /// Creates one with no pending signal.
    pub fn new() -> Result<Self, PtyError> {
        let fd = crate::ffi::eventfd().map_err(PtyError::EventFd)?;
        Ok(Self {
            file: File::from(fd),
        })
    }

    /// Makes the fd readable. Safe from any thread; never blocks (a saturated
    /// counter is still readable, so a failed add loses nothing).
    pub fn signal(&self) {
        if let Err(e) = (&self.file).write(&1u64.to_ne_bytes()) {
            if e.kind() != ErrorKind::WouldBlock {
                log::warn!("eventfd signal failed: {e}");
            }
        }
    }

    /// Clears every pending signal; returns at once when there is none.
    pub fn reset(&self) {
        let mut buf = [0u8; 8];
        if let Err(e) = (&self.file).read(&mut buf) {
            if e.kind() != ErrorKind::WouldBlock {
                log::warn!("eventfd reset failed: {e}");
            }
        }
    }

    /// For poll(2); valid while `self` lives.
    pub fn as_fd(&self) -> BorrowedFd<'_> {
        self.file.as_fd()
    }
}

/// The writer signals it when its queue becomes non-empty, so the parse
/// thread's next poll asks for POLLOUT.
impl crate::writer::WriteSignal for EventFd {
    fn queue_nonempty(&self) {
        self.signal()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::fd::AsRawFd;

    /// The value of `key` in this process's `/proc` fdinfo for `fd`.
    fn fdinfo(fd: &EventFd, key: &str) -> String {
        let path = format!("/proc/self/fdinfo/{}", fd.as_fd().as_raw_fd());
        let text = std::fs::read_to_string(path).expect("fdinfo is readable");
        text.lines()
            .find_map(|line| line.strip_prefix(key))
            .expect("fdinfo has the key")
            .trim()
            .to_owned()
    }

    /// The eventfd counter, which the kernel prints in hex.
    fn count(fd: &EventFd) -> u64 {
        u64::from_str_radix(&fdinfo(fd, "eventfd-count:"), 16).expect("hex counter")
    }

    #[test]
    fn signals_add_up_and_a_reset_clears_them() {
        let fd = EventFd::new().expect("eventfd");
        assert_eq!(count(&fd), 0);
        fd.signal();
        fd.signal();
        assert_eq!(count(&fd), 2);
        fd.reset();
        assert_eq!(count(&fd), 0);
        fd.reset(); // nothing pending: returns at once, the fd is non-blocking
    }

    #[test]
    fn it_is_non_blocking_and_close_on_exec() {
        let fd = EventFd::new().expect("eventfd");
        let flags = u32::from_str_radix(&fdinfo(&fd, "flags:"), 8).expect("octal flags");
        assert_ne!(flags & libc::O_NONBLOCK as u32, 0, "flags {flags:o}");
        assert_ne!(flags & libc::O_CLOEXEC as u32, 0, "flags {flags:o}");
    }

    #[test]
    fn it_is_the_writers_signal() {
        let fd = std::sync::Arc::new(EventFd::new().expect("eventfd"));
        let signal: std::sync::Arc<dyn crate::writer::WriteSignal> = fd.clone();
        signal.queue_nonempty();
        assert_eq!(count(&fd), 1);
    }
}
