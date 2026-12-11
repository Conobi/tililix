//! Length-prefixed frames on a stream socket, with file descriptors riding
//! along as `SCM_RIGHTS`.
//!
//! A frame is a little-endian `u32` payload length, then the payload. The
//! descriptors of a frame are attached to its first byte (the kernel delivers
//! them with the `recvmsg` that reads it, and never merges them into a read
//! of an earlier frame), so each `recvmsg` here reads at most the rest of the
//! current frame.

use std::io;
use std::os::fd::{AsFd, BorrowedFd, OwnedFd};
use std::os::unix::net::UnixStream;

/// Largest payload either side accepts; a bigger length header is a protocol
/// violation and the connection is abandoned before any allocation.
pub const MAX_FRAME_LEN: usize = 1 << 20;

/// Most descriptors one frame may carry.
pub const MAX_FDS: usize = 4;

/// One received frame.
#[derive(Debug)]
pub struct Frame {
    /// The bytes after the length header.
    pub payload: Vec<u8>,
    /// Descriptors received with it, close-on-exec; dropping them closes them.
    pub fds: Vec<OwnedFd>,
}

/// Why a frame could not be read or written. Every variant but `Io` leaves
/// the stream out of step: the caller closes the connection.
#[derive(Debug, thiserror::Error)]
pub enum FrameError {
    /// The socket failed or timed out.
    #[error("socket I/O failed: {0}")]
    Io(#[from] io::Error),
    /// A length header or payload beyond [`MAX_FRAME_LEN`].
    #[error("frame of {0} bytes exceeds the limit")]
    TooLarge(usize),
    /// The peer closed the socket in the middle of a frame.
    #[error("the peer closed the socket inside a frame")]
    Truncated,
    /// More than [`MAX_FDS`] descriptors in one frame (extra ones are closed).
    #[error("more than {MAX_FDS} descriptors in one frame")]
    TooManyFds,
}

/// Sends `payload` as one frame carrying `fds`.
///
/// # Errors
///
/// [`FrameError::TooLarge`] and [`FrameError::TooManyFds`] before anything is
/// sent; [`FrameError::Io`] if the socket fails (a write timeout included).
pub fn write_frame(
    sock: &UnixStream,
    payload: &[u8],
    fds: &[BorrowedFd<'_>],
) -> Result<(), FrameError> {
    if fds.len() > MAX_FDS {
        return Err(FrameError::TooManyFds);
    }
    let len = u32::try_from(payload.len())
        .ok()
        .filter(|_| payload.len() <= MAX_FRAME_LEN)
        .ok_or(FrameError::TooLarge(payload.len()))?;
    let mut buf = Vec::with_capacity(4 + payload.len());
    buf.extend_from_slice(&len.to_le_bytes());
    buf.extend_from_slice(payload);
    // The descriptors go with the first byte; a partial send continues without them.
    let mut sent = crate::ffi::send_with_fds(sock.as_fd(), &buf, fds)?;
    while sent < buf.len() {
        let n = crate::ffi::send_with_fds(sock.as_fd(), &buf[sent..], &[])?;
        if n == 0 {
            return Err(io::Error::from(io::ErrorKind::WriteZero).into());
        }
        sent += n;
    }
    Ok(())
}

/// Reads one frame. `Ok(None)` is a clean end of stream between frames.
///
/// # Errors
///
/// [`FrameError::TooLarge`] for a length header above the limit (nothing is
/// allocated), [`FrameError::Truncated`] for a stream that ends inside a
/// frame, [`FrameError::TooManyFds`], [`FrameError::Io`] (a read timeout
/// included).
pub fn read_frame(sock: &UnixStream) -> Result<Option<Frame>, FrameError> {
    let mut fds = Vec::new();
    let mut header = [0u8; 4];
    match fill(sock, &mut header, &mut fds)? {
        0 => return Ok(None),
        4 => {}
        _ => return Err(FrameError::Truncated),
    }
    let len = u32::from_le_bytes(header) as usize;
    if len > MAX_FRAME_LEN {
        return Err(FrameError::TooLarge(len));
    }
    let mut payload = vec![0u8; len];
    if fill(sock, &mut payload, &mut fds)? < len {
        return Err(FrameError::Truncated);
    }
    Ok(Some(Frame { payload, fds }))
}

/// Reads until `buf` is full or the stream ends; returns the byte count.
/// Descriptors that arrive meanwhile are appended to `fds`.
fn fill(sock: &UnixStream, buf: &mut [u8], fds: &mut Vec<OwnedFd>) -> Result<usize, FrameError> {
    let mut filled = 0;
    while filled < buf.len() {
        let received = crate::ffi::recv_with_fds(sock.as_fd(), &mut buf[filled..], fds)?;
        if received.truncated || fds.len() > MAX_FDS {
            return Err(FrameError::TooManyFds);
        }
        if received.len == 0 {
            break;
        }
        filled += received.len;
    }
    Ok(filled)
}

/// Sends `raw` bytes with `fds` attached, with none of `write_frame`'s checks.
/// For adversarial tests of the reader on the other end; not for production use.
#[doc(hidden)]
pub fn send_unchecked_for_tests(sock: &UnixStream, raw: &[u8], fds: &[BorrowedFd<'_>]) {
    let mut sent = crate::ffi::send_with_fds(sock.as_fd(), raw, fds).expect("raw send");
    while sent < raw.len() {
        sent += crate::ffi::send_with_fds(sock.as_fd(), &raw[sent..], &[]).expect("raw send");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::os::fd::AsRawFd;

    fn pair() -> (UnixStream, UnixStream) {
        let (a, b) = UnixStream::pair().expect("socketpair");
        let timeout = Some(std::time::Duration::from_secs(5));
        a.set_read_timeout(timeout).expect("timeout");
        b.set_read_timeout(timeout).expect("timeout");
        (a, b)
    }

    #[test]
    fn a_payload_round_trips() {
        let (a, b) = pair();
        write_frame(&a, b"hello", &[]).expect("write");
        let frame = read_frame(&b).expect("read").expect("a frame");
        assert_eq!(frame.payload, b"hello");
        assert!(frame.fds.is_empty());
    }

    #[test]
    fn an_empty_payload_round_trips() {
        let (a, b) = pair();
        write_frame(&a, b"", &[]).expect("write");
        assert_eq!(read_frame(&b).expect("read").expect("frame").payload, b"");
    }

    #[test]
    fn frames_stay_separate_when_sent_back_to_back() {
        let (a, b) = pair();
        for n in 0..50u8 {
            write_frame(&a, &[n; 7], &[]).expect("write");
        }
        for n in 0..50u8 {
            assert_eq!(
                read_frame(&b).expect("read").expect("frame").payload,
                [n; 7]
            );
        }
    }

    #[test]
    fn a_descriptor_arrives_usable_and_close_on_exec() {
        let (a, b) = pair();
        let (mut reader, writer) = std::io::pipe().expect("pipe");
        write_frame(&a, b"fd", &[writer.as_fd()]).expect("write");
        let frame = read_frame(&b).expect("read").expect("frame");
        assert_eq!(frame.fds.len(), 1);
        let mut received = std::fs::File::from(frame.fds.into_iter().next().expect("one fd"));
        received
            .write_all(b"ping")
            .expect("write through the received fd");
        drop(writer);
        drop(received);
        let mut text = String::new();
        reader.read_to_string(&mut text).expect("read the pipe");
        assert_eq!(text, "ping");
    }

    #[test]
    fn received_descriptors_are_close_on_exec() {
        let (a, b) = pair();
        let (_reader, writer) = std::io::pipe().expect("pipe");
        write_frame(&a, b"fd", &[writer.as_fd()]).expect("write");
        let frame = read_frame(&b).expect("read").expect("frame");
        let raw = frame.fds[0].as_raw_fd();
        let info = std::fs::read_to_string(format!("/proc/self/fdinfo/{raw}")).expect("fdinfo");
        let flags = info
            .lines()
            .find_map(|l| l.strip_prefix("flags:"))
            .expect("a flags line");
        let flags = u32::from_str_radix(flags.trim(), 8).expect("octal flags");
        assert_ne!(flags & 0o2000000, 0, "O_CLOEXEC is missing: {flags:o}");
    }

    #[test]
    fn a_clean_end_of_stream_is_none() {
        let (a, b) = pair();
        drop(a);
        assert!(read_frame(&b).expect("read").is_none());
    }

    #[test]
    fn a_length_above_the_limit_fails_before_allocating() {
        let (mut a, b) = pair();
        a.write_all(&u32::MAX.to_le_bytes()).expect("raw header");
        assert!(matches!(read_frame(&b), Err(FrameError::TooLarge(n)) if n == u32::MAX as usize));
    }

    #[test]
    fn writing_an_oversized_payload_is_refused_locally() {
        let (a, _b) = pair();
        let big = vec![0u8; MAX_FRAME_LEN + 1];
        assert!(matches!(
            write_frame(&a, &big, &[]),
            Err(FrameError::TooLarge(_))
        ));
    }

    #[test]
    fn a_peer_closing_inside_the_header_or_the_payload_is_truncation() {
        let (mut a, b) = pair();
        a.write_all(&[1, 0]).expect("half a header");
        drop(a);
        assert!(matches!(read_frame(&b), Err(FrameError::Truncated)));

        let (mut a, b) = pair();
        a.write_all(&10u32.to_le_bytes()).expect("header");
        a.write_all(b"abc").expect("a third of the payload");
        drop(a);
        assert!(matches!(read_frame(&b), Err(FrameError::Truncated)));
    }

    #[test]
    fn more_descriptors_than_the_limit_are_refused_on_both_ends() {
        let (a, b) = pair();
        let pipes: Vec<_> = (0..MAX_FDS + 1)
            .map(|_| std::io::pipe().expect("pipe"))
            .collect();
        let fds: Vec<_> = pipes.iter().map(|(_, w)| w.as_fd()).collect();
        assert!(matches!(
            write_frame(&a, b"x", &fds),
            Err(FrameError::TooManyFds)
        ));
        // A peer that bypasses the writer's check is still refused by the reader.
        let mut raw = 1u32.to_le_bytes().to_vec();
        raw.push(b'x');
        crate::ffi::send_with_fds(a.as_fd(), &raw, &fds).expect("raw send");
        assert!(matches!(read_frame(&b), Err(FrameError::TooManyFds)));
    }

    #[test]
    fn a_stalled_peer_times_out_instead_of_blocking_forever() {
        let (mut a, b) = pair();
        b.set_read_timeout(Some(std::time::Duration::from_millis(100)))
            .expect("timeout");
        a.write_all(&10u32.to_le_bytes()).expect("header only");
        assert!(
            matches!(read_frame(&b), Err(FrameError::Io(e)) if e.kind() == io::ErrorKind::WouldBlock)
        );
        drop(a);
    }
}
