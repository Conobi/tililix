//! Reads from the PTY master and the parse thread's poll(2): the master for output
//! (and writability while the writer has a queue), plus the pane's eventfd.

use std::io::ErrorKind;
use std::os::fd::{AsFd, AsRawFd, BorrowedFd, OwnedFd};
use std::sync::Arc;

use crate::eventfd::EventFd;
use crate::PtyError;

/// What one read returned.
#[derive(Debug, PartialEq, Eq)]
pub enum ReadOutcome {
    /// This many bytes are at the start of the buffer.
    Data(usize),
    /// Nothing to read right now (the master is non-blocking).
    WouldBlock,
    /// The slave side closed: read returned 0 or EIO. Normal end of output.
    Eof,
}

/// Reads the shared master fd; it never closes it (the last `Arc` holder does).
#[derive(Debug)]
pub struct PtyReader {
    fd: Arc<OwnedFd>,
}

impl PtyReader {
    /// Shares `fd` with the writer and the `PtyProcess`.
    pub fn new(fd: Arc<OwnedFd>) -> Self {
        Self { fd }
    }

    /// One read into `buf` (non-empty). EINTR retried; other errors are Err
    /// (the caller logs them and treats them as `Eof`).
    pub fn read(&self, buf: &mut [u8]) -> Result<ReadOutcome, PtyError> {
        debug_assert!(!buf.is_empty(), "an empty read would look like EOF");
        loop {
            return match crate::ffi::read(self.fd.as_fd(), buf) {
                Ok(0) => Ok(ReadOutcome::Eof),
                Ok(n) => Ok(ReadOutcome::Data(n)),
                Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                Err(e) if e.kind() == ErrorKind::WouldBlock => Ok(ReadOutcome::WouldBlock),
                Err(e) if e.raw_os_error() == Some(libc::EIO) => Ok(ReadOutcome::Eof),
                Err(e) => Err(PtyError::Read(e)),
            };
        }
    }
}

/// Which of the parse thread's fds are ready after `poll_master`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Readiness {
    /// Output, a hang-up or an error on the master: read it to find out which.
    pub readable: bool,
    /// The master accepts writes (only reported when asked for).
    pub writable: bool,
    /// The eventfd was signalled: reset it, then check for shutdown.
    pub woken: bool,
}

/// Blocks in poll(2) on the master (POLLIN, + POLLOUT when `want_write`) and
/// the eventfd. No timeout. EINTR retried.
///
/// Called with no lock held. A closed fd (POLLNVAL) is an error, never a spin.
pub fn poll_master(
    master: BorrowedFd<'_>,
    want_write: bool,
    wakeup: &EventFd,
) -> Result<Readiness, PtyError> {
    poll_master_for(master, true, want_write, wakeup)
}

/// [`poll_master`] that may leave POLLIN out: with `want_read` false, pending
/// output is not reported (the kernel's PTY buffer fills and the program
/// blocks: backpressure), while a hang-up or error and the eventfd still are.
/// The parse thread does this while a Kitty request holds its input.
pub fn poll_master_for(
    master: BorrowedFd<'_>,
    want_read: bool,
    want_write: bool,
    wakeup: &EventFd,
) -> Result<Readiness, PtyError> {
    let mut events = if want_read { libc::POLLIN } else { 0 };
    if want_write {
        events |= libc::POLLOUT;
    }
    let mut fds = [
        libc::pollfd {
            fd: master.as_raw_fd(),
            events,
            revents: 0,
        },
        libc::pollfd {
            fd: wakeup.as_fd().as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        },
    ];
    crate::ffi::poll_forever(&mut fds).map_err(PtyError::Poll)?;
    let (m, w) = (fds[0].revents, fds[1].revents);
    if (m | w) & libc::POLLNVAL != 0 {
        return Err(PtyError::Poll(std::io::Error::from_raw_os_error(
            libc::EBADF,
        )));
    }
    Ok(Readiness {
        readable: m & (libc::POLLIN | libc::POLLHUP | libc::POLLERR) != 0,
        writable: m & libc::POLLOUT != 0,
        woken: w & libc::POLLIN != 0,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::os::unix::net::UnixStream;

    /// A non-blocking socket standing in for the master, and its peer.
    pub(super) fn pair() -> (Arc<OwnedFd>, UnixStream) {
        let (ours, theirs) = UnixStream::pair().expect("socketpair");
        ours.set_nonblocking(true).expect("non-blocking");
        (Arc::new(OwnedFd::from(ours)), theirs)
    }

    #[test]
    fn nothing_then_data_then_eof() {
        let (fd, mut peer) = pair();
        let reader = PtyReader::new(fd);
        let mut buf = [0u8; 16];
        assert_eq!(
            reader.read(&mut buf).expect("read"),
            ReadOutcome::WouldBlock
        );
        peer.write_all(b"abc").expect("write");
        assert_eq!(reader.read(&mut buf).expect("read"), ReadOutcome::Data(3));
        assert_eq!(&buf[..3], b"abc");
        drop(peer);
        assert_eq!(reader.read(&mut buf).expect("read"), ReadOutcome::Eof);
    }

    #[test]
    fn a_paused_poll_ignores_pending_input() {
        let (fd, mut peer) = pair();
        let wake = EventFd::new().expect("eventfd");
        peer.write_all(b"x").expect("write");
        // Reading is off: the pending byte is not reported, the eventfd still is.
        wake.signal();
        let ready = poll_master_for(fd.as_fd(), false, false, &wake).expect("poll");
        assert!(!ready.readable && ready.woken, "{ready:?}");
        wake.reset();
        assert!(
            poll_master_for(fd.as_fd(), true, false, &wake)
                .expect("poll")
                .readable
        );
    }

    #[test]
    fn a_paused_poll_still_reports_a_hang_up() {
        let (fd, peer) = pair();
        let wake = EventFd::new().expect("eventfd");
        drop(peer);
        let ready = poll_master_for(fd.as_fd(), false, false, &wake).expect("poll");
        assert!(ready.readable, "a hang-up must be read to be seen");
    }

    use crate::eventfd::EventFd;
    use std::time::Duration;

    #[test]
    fn readable_when_output_waits() {
        let (fd, mut peer) = pair();
        let wake = EventFd::new().expect("eventfd");
        peer.write_all(b"x").expect("write");
        let ready = poll_master(fd.as_fd(), false, &wake).expect("poll");
        assert_eq!(
            ready,
            Readiness {
                readable: true,
                writable: false,
                woken: false
            }
        );
    }

    #[test]
    fn writable_only_when_asked() {
        let (fd, mut peer) = pair();
        let wake = EventFd::new().expect("eventfd");
        peer.write_all(b"x").expect("write");
        let ready = poll_master(fd.as_fd(), true, &wake).expect("poll");
        assert!(
            ready.readable && ready.writable && !ready.woken,
            "{ready:?}"
        );
    }

    /// The outcome does not depend on the delay: a signal sent before the
    /// poll starts is still pending when it does. The delay only makes the
    /// poll block first in the usual case.
    #[test]
    fn the_eventfd_wakes_a_blocked_poll() {
        let (fd, _peer) = pair();
        let wake = Arc::new(EventFd::new().expect("eventfd"));
        let signaller = {
            let wake = wake.clone();
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(50));
                wake.signal();
            })
        };
        let ready = poll_master(fd.as_fd(), false, &wake).expect("poll");
        assert_eq!(
            ready,
            Readiness {
                woken: true,
                ..Readiness::default()
            }
        );
        signaller.join().expect("signaller");
    }

    #[test]
    fn a_hang_up_reads_as_readable() {
        let (fd, peer) = pair();
        let wake = EventFd::new().expect("eventfd");
        drop(peer);
        assert!(
            poll_master(fd.as_fd(), false, &wake)
                .expect("poll")
                .readable
        );
    }
}
