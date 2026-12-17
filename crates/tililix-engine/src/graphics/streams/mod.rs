//! The APC `G` byte machine: collects the control section, decides what the payload is for,
//! stages it, and runs the command at `End`.
//!
//! Nothing is applied before `End`. A refused command's payload is drained (never staged); a
//! charge the budget refuses aborts the stream with `ENOSPC`; any abort drops an unfinished
//! chunked transfer.

use crate::graphics::command::{Command, Identifiers, Quiet};
use crate::graphics::request::{RequestSink, Step};
use crate::graphics::response::{InvalWhat, KittyMessage, KittyResponse};
use crate::graphics::transfer::{Fail, LoadCx, Stage, Start, Transfers};
use crate::parser::{AbortReason, Flow, StreamEvent, StreamKind};

/// What the machine needs from the screen it runs on.
pub trait ApcHost {
    /// The loader state and its borrowed context, or `None` when graphics are off (the stream is
    /// skipped with no reply, even to a query).
    fn parts(&mut self) -> Option<(&mut Transfers, LoadCx<'_>)>;

    /// Runs a command that is not a transmission (placement, delete, animation, compose) and
    /// returns its reply.
    fn exec_other(&mut self, command: Command) -> Option<KittyResponse>;
}

/// Everything one event may touch besides the machine itself.
pub struct ApcCx<'a> {
    /// The screen.
    pub host: &'a mut dyn ApcHost,
    /// Where suspending requests go.
    pub requests: &'a mut dyn RequestSink,
    /// Receives each reply, in order.
    pub reply: &'a mut dyn FnMut(KittyResponse),
}

enum Mode {
    Stage(Box<Stage>),
    Reject(Option<KittyResponse>),
    Other(Command),
    Ignore,
}

enum State {
    Idle,
    /// The bytes before the first `;`, at most `control_max`.
    Control(Vec<u8>),
    Payload(Mode),
}

/// The string-level state of an APC `G` stream.
pub struct KittyStreams {
    state: State,
    control_max: usize,
    graphics_off_skips: u64,
}

/// `i`, `I`, `p` and `q` read from a control prefix, for a reply to a command that cannot be read.
///
/// `next` is the byte after the prefix. Unless it is a `,`, the last pair was cut and its digits
/// are a number the program did not send, so it is not read.
fn prefix_ids(prefix: &[u8], next: Option<u8>) -> (Identifiers, Quiet) {
    let mut ids = Identifiers {
        image_id: 0,
        image_number: 0,
        placement_id: 0,
    };
    let mut quiet = Quiet::No;
    let whole = if next == Some(b',') {
        prefix
    } else {
        let cut = prefix.iter().rposition(|b| *b == b',');
        prefix.get(..cut.unwrap_or(0)).unwrap_or(&[])
    };
    for pair in whole.split(|b| *b == b',') {
        let (Some(&key), Some(b'=')) = (pair.first(), pair.get(1)) else {
            continue;
        };
        let digits = pair.get(2..).unwrap_or(&[]);
        let value = digits.iter().try_fold(0_u32, |acc, d| {
            if d.is_ascii_digit() {
                acc.checked_mul(10)?
                    .checked_add(u32::from(*d).saturating_sub(u32::from(b'0')))
            } else {
                None
            }
        });
        let Some(n) = value else { continue };
        match key {
            b'i' => ids.image_id = n,
            b'I' => ids.image_number = n,
            b'p' => ids.placement_id = n,
            b'q' => {
                quiet = match n {
                    0 => Quiet::No,
                    1 => Quiet::Ok,
                    _ => Quiet::Failures,
                }
            }
            _ => {}
        }
    }
    (ids, quiet)
}

impl KittyStreams {
    /// An idle machine; the control section is capped by `limits.control_bytes()`.
    pub fn new(limits: &crate::graphics::limits::GraphicsLimits) -> KittyStreams {
        KittyStreams {
            state: State::Idle,
            control_max: usize::try_from(limits.control_bytes()).unwrap_or(usize::MAX),
            graphics_off_skips: 0,
        }
    }

    /// Streams skipped because graphics were off.
    pub fn graphics_off_skips(&self) -> u64 {
        self.graphics_off_skips
    }

    /// Handles one parser event of an APC `G` stream (events of other kinds are ignored).
    pub fn apc_event(&mut self, event: StreamEvent<'_>, cx: &mut ApcCx<'_>) -> Flow {
        match event {
            StreamEvent::Begin(StreamKind::ApcKitty) => self.begin(cx),
            StreamEvent::Begin(_) => Flow::Continue,
            StreamEvent::Data(bytes) => self.data(bytes, cx),
            StreamEvent::End(_) => self.end(cx),
            StreamEvent::Abort(reason) => {
                self.abort(reason, cx);
                Flow::Continue
            }
        }
    }

    /// Drops any partial state (RIS, a screen switch); the loading transfer is the loader's.
    pub fn reset(&mut self) {
        self.state = State::Idle;
    }

    fn begin(&mut self, cx: &mut ApcCx<'_>) -> Flow {
        let was_open = !matches!(self.state, State::Idle);
        self.state = State::Idle;
        let Some((transfers, _)) = cx.host.parts() else {
            self.graphics_off_skips = self.graphics_off_skips.saturating_add(1);
            return Flow::AbortStream;
        };
        if was_open {
            let counter = &mut transfers.stats_mut().begin_resets;
            *counter = counter.saturating_add(1);
        }
        transfers.begin_apc();
        self.state = State::Control(Vec::new());
        Flow::Continue
    }

    fn data(&mut self, bytes: &[u8], cx: &mut ApcCx<'_>) -> Flow {
        if matches!(self.state, State::Idle) {
            return Flow::Continue;
        }
        if let Some((transfers, _)) = cx.host.parts() {
            transfers.earn(bytes.len() as u64);
        }
        let mut payload = bytes;
        if let State::Control(buf) = &mut self.state {
            let cut = bytes.iter().position(|b| *b == b';');
            let head = cut.map_or(bytes, |i| bytes.get(..i).unwrap_or(&[]));
            let room = self.control_max.saturating_sub(buf.len());
            buf.extend_from_slice(head.get(..room.min(head.len())).unwrap_or(&[]));
            if head.len() > room {
                return self.control_too_long(head.get(room).copied(), cx);
            }
            let Some(i) = cut else {
                return Flow::Continue;
            };
            payload = bytes.get(i.saturating_add(1)..).unwrap_or(&[]);
            let control = std::mem::take(buf);
            match self.mode_for(&control, cx) {
                Some(mode) => self.state = State::Payload(mode),
                None => return Flow::AbortStream,
            }
        }
        self.payload(payload, cx)
    }

    /// The control section is complete: asks the loader what to do with the payload.
    fn mode_for(&mut self, control: &[u8], cx: &mut ApcCx<'_>) -> Option<Mode> {
        let (transfers, mut load) = cx.host.parts()?;
        Some(match transfers.start(control, &mut load) {
            Start::Stage(stage) => Mode::Stage(stage),
            Start::Reject(reply) => Mode::Reject(reply),
            Start::Other(command) => Mode::Other(command),
            Start::Skip => Mode::Ignore,
        })
    }

    fn control_too_long(&mut self, next: Option<u8>, cx: &mut ApcCx<'_>) -> Flow {
        let State::Control(prefix) = std::mem::replace(&mut self.state, State::Idle) else {
            return Flow::Continue;
        };
        let (ids, quiet) = prefix_ids(&prefix, next);
        let reply = match cx.host.parts() {
            Some((transfers, _)) => {
                transfers.abort_load();
                let message = KittyMessage::Inval(InvalWhat::ControlTooLong);
                transfers.reply_to(&ids, message, quiet)
            }
            None => None,
        };
        if let Some(reply) = reply {
            (cx.reply)(reply);
        }
        Flow::AbortStream
    }

    fn payload(&mut self, bytes: &[u8], cx: &mut ApcCx<'_>) -> Flow {
        let State::Payload(Mode::Stage(stage)) = &mut self.state else {
            return Flow::Continue;
        };
        if bytes.is_empty() {
            return Flow::Continue;
        }
        let Some((transfers, mut load)) = cx.host.parts() else {
            return Flow::Continue;
        };
        let Err(fail) = transfers.stage_data(stage, bytes, &mut load) else {
            return Flow::Continue;
        };
        let reply = transfers.refuse(stage, fail);
        self.state = State::Idle;
        if let Some(reply) = reply {
            (cx.reply)(reply);
        }
        Flow::AbortStream
    }

    fn end(&mut self, cx: &mut ApcCx<'_>) -> Flow {
        let mode = match std::mem::replace(&mut self.state, State::Idle) {
            State::Idle => return Flow::Continue,
            State::Control(control) => match self.mode_for(&control, cx) {
                Some(mode) => mode,
                None => return Flow::Continue,
            },
            State::Payload(mode) => mode,
        };
        let step = match mode {
            Mode::Stage(stage) => match cx.host.parts() {
                Some((transfers, mut load)) => transfers.end_chunk(*stage, &mut load, cx.requests),
                None => Step::Resolved(None),
            },
            Mode::Reject(reply) => Step::Resolved(reply),
            Mode::Other(command) => Step::Resolved(cx.host.exec_other(command)),
            Mode::Ignore => Step::Resolved(None),
        };
        match step {
            Step::Resolved(Some(reply)) => {
                (cx.reply)(reply);
                Flow::Continue
            }
            Step::Resolved(None) | Step::More => Flow::Continue,
            Step::Suspended(_) => Flow::Stop,
        }
    }

    fn abort(&mut self, reason: AbortReason, cx: &mut ApcCx<'_>) {
        let state = std::mem::replace(&mut self.state, State::Idle);
        let Some((transfers, _)) = cx.host.parts() else {
            return;
        };
        let reply = match (state, reason) {
            (State::Payload(Mode::Stage(stage)), AbortReason::OverBudget) => {
                transfers.refuse(&stage, Fail::NoSpace)
            }
            _ => {
                transfers.abort_load();
                None
            }
        };
        if let Some(reply) = reply {
            (cx.reply)(reply);
        }
    }
}
