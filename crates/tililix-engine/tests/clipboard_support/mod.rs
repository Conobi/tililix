//! Shared by the clipboard integration tests: base64, packet builders, a recording host and a
//! machine that drives `ClipboardStreams` with hand-built stream events.
#![allow(dead_code, clippy::arithmetic_side_effects, clippy::indexing_slicing)]

use tililix_engine::clipboard::QueueHost;
use tililix_engine::clipboard::{
    ClipboardCx, ClipboardHost, ClipboardLocation, ClipboardPolicy, ClipboardStreams,
    ClipboardWrite, ReadOutcome, ReadPolicy,
};
use tililix_engine::effects::{
    reply_bytes, DrainBudget, Effect, Effects, Reply, ReplyQueue, Request, RequestId, RequestTable,
    Resolution, DEFAULT_MAX_READS, REPLY_QUEUE_CAP,
};
use tililix_engine::parser::{AbortReason, Flow, StreamEvent, StreamKind, Terminator};
use tililix_engine::parser::{Event, Parser, Sink, ValidatedLimits};

/// RFC 4648 base64 with padding.
pub fn b64(data: &[u8]) -> String {
    const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let n = chunk
            .iter()
            .enumerate()
            .fold(0_u32, |acc, (i, &b)| acc | (u32::from(b) << (16 - 8 * i)));
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(A[((n >> (18 - 6 * i)) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// A whole OSC 52 string ended by BEL.
pub fn osc52(location: &str, payload: &str) -> Vec<u8> {
    format!("\x1b]52;{location};{payload}\x07").into_bytes()
}

/// A whole OSC 5522 string ended by ST; `payload` follows a second `;`.
pub fn k5522(meta: &str, payload: Option<&str>) -> Vec<u8> {
    match payload {
        Some(p) => format!("\x1b]5522;{meta};{p}\x1b\\"),
        None => format!("\x1b]5522;{meta}\x1b\\"),
    }
    .into_bytes()
}

/// `type=wdata:mime=<b64 mime>` with `data` already base64.
pub fn wdata(mime: &str, data: &str) -> Vec<u8> {
    k5522(
        &format!("type=wdata:mime={}", b64(mime.as_bytes())),
        Some(data),
    )
}

/// The commit packet.
pub fn commit() -> Vec<u8> {
    k5522("type=wdata", None)
}

/// One OSC 5522 write transaction of `data` under `mime`, both given as plain text.
pub fn kitty_write(mime: &str, data: &[u8]) -> Vec<u8> {
    let mut out = k5522("type=write", None);
    out.extend(wdata(mime, &b64(data)));
    out.extend(commit());
    out
}

/// Records what a machine does to its host.
#[derive(Default)]
pub struct Recorder {
    pub writes: Vec<ClipboardWrite>,
    pub replies: Vec<Vec<u8>>,
    pub reads: Vec<(ClipboardLocation, Terminator, bool)>,
}

impl ClipboardHost for Recorder {
    fn write(&mut self, write: ClipboardWrite) {
        self.writes.push(write);
    }

    fn reply(&mut self, reply: Reply<'_>) {
        self.replies.push(reply_bytes(&reply));
    }

    fn read(
        &mut self,
        location: ClipboardLocation,
        terminator: Terminator,
        allowed: bool,
    ) -> ReadOutcome {
        self.reads.push((location, terminator, allowed));
        if allowed {
            ReadOutcome::Asked
        } else {
            ReadOutcome::Refused
        }
    }
}

/// `ClipboardStreams` with a recording host, driven by hand-built events.
pub struct Machine {
    pub streams: ClipboardStreams,
    pub host: Recorder,
    pub policy: ClipboardPolicy,
    /// Largest `Data` slice sent.
    pub step: usize,
}

impl Machine {
    pub fn new(write: bool, read: ReadPolicy) -> Machine {
        Machine {
            streams: ClipboardStreams::new(),
            host: Recorder::default(),
            policy: ClipboardPolicy { write, read },
            step: usize::MAX,
        }
    }

    pub fn event(&mut self, event: StreamEvent<'_>) -> Flow {
        let mut cx = ClipboardCx {
            policy: &self.policy,
            host: &mut self.host,
        };
        self.streams.event(event, &mut cx)
    }

    /// `Begin`, `Data` in slices of `step`, `End`; `true` when the machine aborted the stream
    /// (then no `End` is sent, as the parser does).
    pub fn send(&mut self, kind: StreamKind, data: &[u8], terminator: Terminator) -> bool {
        self.event(StreamEvent::Begin(kind));
        for chunk in data.chunks(self.step.max(1)) {
            if self.event(StreamEvent::Data(chunk)) == Flow::AbortStream {
                return true;
            }
        }
        self.event(StreamEvent::End(terminator));
        false
    }

    /// `Begin` and the data, then `Abort(Cancelled)`.
    pub fn cancelled(&mut self, kind: StreamKind, data: &[u8]) {
        self.event(StreamEvent::Begin(kind));
        for chunk in data.chunks(self.step.max(1)) {
            if self.event(StreamEvent::Data(chunk)) == Flow::AbortStream {
                return;
            }
        }
        self.event(StreamEvent::Abort(AbortReason::Cancelled));
    }

    pub fn osc52(&mut self, data: &str) -> bool {
        self.send(StreamKind::Osc52, data.as_bytes(), Terminator::Bel)
    }

    pub fn osc1337(&mut self, data: &str) -> bool {
        self.send(StreamKind::Osc1337, data.as_bytes(), Terminator::Bel)
    }

    /// An OSC 5522 string ended by ST.
    pub fn k5522(&mut self, meta: &str, payload: Option<&str>) -> bool {
        let data = match payload {
            Some(p) => format!("{meta};{p}"),
            None => meta.to_owned(),
        };
        self.send(StreamKind::Osc5522, data.as_bytes(), Terminator::St)
    }

    pub fn take_writes(&mut self) -> Vec<ClipboardWrite> {
        std::mem::take(&mut self.host.writes)
    }

    pub fn take_replies(&mut self) -> Vec<String> {
        std::mem::take(&mut self.host.replies)
            .iter()
            .map(|r| String::from_utf8_lossy(r).into_owned())
            .collect()
    }
}

pub fn write_of(location: ClipboardLocation, text: &str) -> ClipboardWrite {
    ClipboardWrite {
        location,
        text: Some(text.to_owned()),
    }
}

pub fn clear_of(location: ClipboardLocation) -> ClipboardWrite {
    ClipboardWrite {
        location,
        text: None,
    }
}

/// What a feed asked of the host, in drain order.
pub struct Drained {
    pub writes: Vec<ClipboardWrite>,
    pub requests: Vec<(RequestId, Request)>,
}

/// The real parser, `ClipboardStreams` and the real queue-backed host, wired as the facade will.
pub struct Rig {
    pub parser: Parser,
    pub streams: ClipboardStreams,
    pub effects: Effects,
    pub queue: ReplyQueue,
    pub table: RequestTable,
    pub policy: ClipboardPolicy,
}

struct Bridge<'a> {
    streams: &'a mut ClipboardStreams,
    host: QueueHost<'a>,
    policy: &'a ClipboardPolicy,
}

impl Sink for Bridge<'_> {
    fn event(&mut self, event: Event<'_>) -> Flow {
        match event {
            Event::Stream(stream) => {
                let mut cx = ClipboardCx {
                    policy: self.policy,
                    host: &mut self.host,
                };
                self.streams.event(stream, &mut cx)
            }
            _ => Flow::Continue,
        }
    }
}

impl Rig {
    pub fn new(write: bool, read: ReadPolicy) -> Rig {
        Rig {
            parser: Parser::new(),
            streams: ClipboardStreams::new(),
            effects: Effects::new(DrainBudget::DEFAULT),
            queue: ReplyQueue::new(REPLY_QUEUE_CAP),
            table: RequestTable::new(DEFAULT_MAX_READS),
            policy: ClipboardPolicy { write, read },
        }
    }

    /// Feeds `bytes` through the parser; the sink never stops it, so all of them are consumed.
    pub fn feed(&mut self, bytes: &[u8]) {
        let mut bridge = Bridge {
            streams: &mut self.streams,
            host: QueueHost {
                effects: &mut self.effects,
                queue: &mut self.queue,
                table: &mut self.table,
            },
            policy: &self.policy,
        };
        let used = self
            .parser
            .feed(bytes, &ValidatedLimits::DEFAULT, &mut bridge);
        assert_eq!(used, bytes.len());
    }

    /// Drains the effects list.
    pub fn take(&mut self) -> Drained {
        let mut drained = Drained {
            writes: Vec::new(),
            requests: Vec::new(),
        };
        for effect in self.effects.drain() {
            match effect {
                Effect::ClipboardWrite(write) => drained.writes.push(write),
                Effect::Request(id, request) => drained.requests.push((id, request)),
                _ => {}
            }
        }
        drained
    }

    /// Every byte the reply queue can release now, consumed.
    pub fn flushed(&mut self) -> Vec<u8> {
        let bytes: Vec<u8> = self.queue.readable().flatten().copied().collect();
        self.queue.consume(bytes.len());
        bytes
    }

    /// The host's answer to request `id`.
    pub fn answer(&mut self, id: RequestId, resolution: Resolution) {
        let taken = self.table.take(id).expect("an outstanding request");
        assert!(self.queue.resolve(taken.slot, resolution));
    }
}
