//! Async read/write wrappers for PTY master file descriptors.
//!
//! Uses [`tokio::io::unix::AsyncFd`] to integrate the raw master fd into
//! the tokio event loop, providing non-blocking reads and writes with
//! correct handling of `EAGAIN` and `EINTR`.
//!
//! A single [`AsyncFd`] registration is shared (via `Arc`) between the
//! reader and writer, because tokio only permits one registration per fd.

use std::io;
use std::os::unix::io::{AsRawFd, BorrowedFd, RawFd};
use std::sync::Arc;

use tokio::io::unix::AsyncFd;
use tokio::io::Interest;

use crate::PtyError;

/// Thin wrapper around a [`RawFd`] that implements [`AsRawFd`].
///
/// Needed because [`AsyncFd`] requires `AsRawFd` on its inner type.
/// This wrapper does **not** own the fd — it is borrowed from a
/// [`PtyProcess`](crate::PtyProcess) that manages the fd's lifetime.
#[derive(Debug, Clone, Copy)]
pub(crate) struct RawFdWrapper(RawFd);

impl AsRawFd for RawFdWrapper {
    fn as_raw_fd(&self) -> RawFd {
        self.0
    }
}

/// Sets a file descriptor to non-blocking mode.
///
/// # Errors
///
/// Returns [`PtyError::Fcntl`] if the `fcntl` call fails.
fn set_nonblocking(fd: RawFd) -> Result<(), PtyError> {
    // SAFETY: F_GETFL and F_SETFL are safe flag operations on valid fds.
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
    if flags == -1 {
        return Err(PtyError::Fcntl(io::Error::last_os_error()));
    }
    let ret = unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) };
    if ret == -1 {
        return Err(PtyError::Fcntl(io::Error::last_os_error()));
    }
    Ok(())
}

/// Creates a shared [`AsyncFd`] registration for both reading and writing.
///
/// Sets the fd to non-blocking mode and registers it with tokio for both
/// read and write interest. Returns an `Arc` that can be cloned for the
/// reader and writer.
///
/// # Errors
///
/// Returns [`PtyError::Fcntl`] if setting non-blocking fails, or
/// [`PtyError::AsyncFd`] if tokio registration fails.
pub(crate) fn create_shared_async_fd(
    fd: BorrowedFd<'_>,
) -> Result<Arc<AsyncFd<RawFdWrapper>>, PtyError> {
    let raw = fd.as_raw_fd();
    set_nonblocking(raw)?;
    let async_fd =
        AsyncFd::with_interest(RawFdWrapper(raw), Interest::READABLE | Interest::WRITABLE)
            .map_err(PtyError::AsyncFd)?;
    Ok(Arc::new(async_fd))
}

/// Async reader for the master side of a PTY.
///
/// Wraps a shared [`AsyncFd`] for integration with tokio's event loop.
/// Reads are non-blocking and correctly retry on `EAGAIN`/`EINTR`.
///
/// # Lifetime
///
/// The reader holds an `Arc` reference to the shared async fd registration.
/// The [`PtyProcess`](crate::PtyProcess) must outlive this reader because
/// it owns the underlying file descriptor.
pub struct AsyncPtyReader {
    async_fd: Arc<AsyncFd<RawFdWrapper>>,
}

/// Async writer for the master side of a PTY.
///
/// Wraps a shared [`AsyncFd`] for integration with tokio's event loop.
/// Writes are non-blocking and correctly retry on `EAGAIN`/`EINTR`.
///
/// # Lifetime
///
/// The writer holds an `Arc` reference to the shared async fd registration.
/// The [`PtyProcess`](crate::PtyProcess) must outlive this writer because
/// it owns the underlying file descriptor.
pub struct AsyncPtyWriter {
    async_fd: Arc<AsyncFd<RawFdWrapper>>,
}

impl AsyncPtyReader {
    /// Creates a new async reader from a shared async fd registration.
    ///
    /// Use [`create_shared_async_fd`] to obtain the shared registration,
    /// then pass a clone of the `Arc` here.
    pub(crate) fn from_shared(async_fd: Arc<AsyncFd<RawFdWrapper>>) -> Self {
        Self { async_fd }
    }

    /// Reads available bytes from the PTY into `buf`.
    ///
    /// Returns the number of bytes read, or 0 if the PTY is closed (EOF).
    /// Awaits until data is available, handling `EAGAIN`/`EINTR` internally.
    ///
    /// # Errors
    ///
    /// Returns [`PtyError::Read`] on I/O errors other than `EAGAIN`/`EINTR`.
    pub async fn read(&self, buf: &mut [u8]) -> Result<usize, PtyError> {
        loop {
            let mut guard = self.async_fd.readable().await.map_err(PtyError::Read)?;

            match guard.try_io(|inner| {
                // SAFETY: We read into a valid buffer slice. The fd is valid
                // because we hold a reference to the PtyProcess that owns it.
                let n = unsafe {
                    libc::read(
                        inner.as_raw_fd(),
                        buf.as_mut_ptr().cast::<libc::c_void>(),
                        buf.len(),
                    )
                };
                if n < 0 {
                    Err(io::Error::last_os_error())
                } else {
                    Ok(n as usize)
                }
            }) {
                Ok(result) => return result.map_err(PtyError::Read),
                Err(_would_block) => {
                    // Spurious wakeup — loop and re-register for readability.
                    continue;
                }
            }
        }
    }
}

impl AsyncPtyWriter {
    /// Creates a new async writer from a shared async fd registration.
    ///
    /// Use [`create_shared_async_fd`] to obtain the shared registration,
    /// then pass a clone of the `Arc` here.
    pub(crate) fn from_shared(async_fd: Arc<AsyncFd<RawFdWrapper>>) -> Self {
        Self { async_fd }
    }

    /// Writes `buf` to the PTY master fd.
    ///
    /// Writes as many bytes as the kernel accepts in one call. Returns the
    /// number of bytes written. The caller should loop if the full buffer
    /// was not consumed.
    ///
    /// # Errors
    ///
    /// Returns [`PtyError::Write`] on I/O errors other than `EAGAIN`/`EINTR`.
    pub async fn write(&self, buf: &[u8]) -> Result<usize, PtyError> {
        loop {
            let mut guard = self.async_fd.writable().await.map_err(PtyError::Write)?;

            match guard.try_io(|inner| {
                // SAFETY: We write from a valid buffer slice. The fd is valid
                // because we hold a reference to the PtyProcess that owns it.
                let n = unsafe {
                    libc::write(
                        inner.as_raw_fd(),
                        buf.as_ptr().cast::<libc::c_void>(),
                        buf.len(),
                    )
                };
                if n < 0 {
                    Err(io::Error::last_os_error())
                } else {
                    Ok(n as usize)
                }
            }) {
                Ok(result) => return result.map_err(PtyError::Write),
                Err(_would_block) => {
                    // Spurious wakeup — loop and re-register for writability.
                    continue;
                }
            }
        }
    }

    /// Writes the entire buffer to the PTY, looping until all bytes are sent.
    ///
    /// # Errors
    ///
    /// Returns [`PtyError::Write`] if any individual write fails.
    pub async fn write_all(&self, buf: &[u8]) -> Result<(), PtyError> {
        let mut offset = 0;
        while offset < buf.len() {
            let n = self.write(&buf[offset..]).await?;
            if n == 0 {
                return Err(PtyError::Write(io::Error::new(
                    io::ErrorKind::WriteZero,
                    "write returned 0 bytes",
                )));
            }
            offset += n;
        }
        Ok(())
    }
}
