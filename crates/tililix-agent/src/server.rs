//! The agent's event loop: one `poll` over the client socket and the signalfd.

use std::os::fd::AsFd;
use std::os::unix::net::UnixStream;
use std::time::Duration;

use tililix_pty::frame::{read_frame, write_frame, Frame, FrameError};
use tililix_pty::host::{poll_readable, SignalFd};
use tililix_pty::wire::{self, ErrorCode, Message};

use crate::session::{Outcome, Session};

/// How long one frame may take to arrive or to be accepted. Idle time between
/// frames is spent in `poll`, not here: only a peer that stalls inside a frame hits it.
const FRAME_TIMEOUT: Duration = Duration::from_secs(5);

/// Serves `socket` until the client leaves, a termination signal arrives or the
/// protocol is violated; every child is hung up on the way out. Returns the
/// process exit code: 0 for an orderly end, 1 for a failure.
pub fn serve(socket: UnixStream, signals: SignalFd, mut session: Session) -> u8 {
    if socket.set_read_timeout(Some(FRAME_TIMEOUT)).is_err()
        || socket.set_write_timeout(Some(FRAME_TIMEOUT)).is_err()
    {
        log::error!("cannot set the socket timeouts");
        return 1;
    }
    let code = run(&socket, &signals, &mut session);
    session.shutdown();
    code
}

/// The loop proper; returns the exit code once it must stop.
fn run(socket: &UnixStream, signals: &SignalFd, session: &mut Session) -> u8 {
    loop {
        let ready = match poll_readable(&[socket.as_fd(), signals.as_fd()]) {
            Ok(ready) => ready,
            Err(e) => {
                log::error!("poll failed: {e}");
                return 1;
            }
        };
        if ready[1] {
            for signo in signals.read() {
                if signo == libc::SIGCHLD {
                    for event in session.reap() {
                        if let Err(e) = send(socket, 0, &event, None) {
                            log::warn!("cannot report an exit: {e}");
                            return 1;
                        }
                    }
                } else {
                    log::info!("signal {signo}: shutting down");
                    return 0;
                }
            }
        }
        if ready[0] {
            match read_frame(socket) {
                Ok(Some(frame)) => match serve_frame(socket, session, frame) {
                    Ok(true) => {}
                    Ok(false) => return 0,
                    Err(e) => {
                        log::warn!("cannot answer: {e}");
                        return 1;
                    }
                },
                Ok(None) => {
                    log::info!("the client closed the socket");
                    return 0;
                }
                Err(e) => {
                    log::warn!("protocol violation: {e}");
                    return 1;
                }
            }
        }
    }
}

/// Decodes one frame, serves it and sends the reply. `Ok(false)` ends the
/// connection (after the reply); a request that does not decode is answered
/// with `Malformed` and the connection carries on, since frames keep it in step.
fn serve_frame(
    socket: &UnixStream,
    session: &mut Session,
    frame: Frame,
) -> Result<bool, FrameError> {
    let fd_count = frame.fds.len();
    let id = wire::peek_id(&frame.payload).unwrap_or(0);
    let outcome = match wire::decode(&frame.payload) {
        Ok((_, message)) => session.handle(message, fd_count),
        Err(e) => crate::session::refused(ErrorCode::Malformed, e.to_string()),
    };
    // Whatever descriptors came with the frame are closed here, handled or not.
    drop(frame.fds);
    let Outcome { reply, stop } = outcome;
    send(
        socket,
        id,
        &reply.message,
        reply.master.as_deref().map(AsFd::as_fd),
    )?;
    Ok(!stop)
}

/// Sends `message` as one frame, with `fd` attached when given.
fn send(
    socket: &UnixStream,
    id: u32,
    message: &Message,
    fd: Option<std::os::fd::BorrowedFd<'_>>,
) -> Result<(), FrameError> {
    let fds: Vec<_> = fd.into_iter().collect();
    write_frame(socket, &wire::encode(id, message), &fds)
}
