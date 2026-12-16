//! A fake store, a fake request sink and a `Loader` that drives `Transfers` without the APC
//! machine. `Rig` (the machine driver) builds on the same fakes.

use std::collections::BTreeSet;

use crate::effects::{Request, RequestId};
use crate::graphics::budget::{Evictor, GraphicsPool, PaneShare, WorkMeter};
use crate::graphics::command::Command;
use crate::graphics::decode::DecodeAnswer;
use crate::graphics::limits::GraphicsLimits;
use crate::graphics::request::FileAnswer;
use crate::graphics::request::{FileMediums, Issued, RequestSink, Step};
use crate::graphics::response::{KittyMessage, KittyResponse};
use crate::graphics::transfer::{LoadCx, Start, Transfers, TransmitStore, Transmitted};
use crate::storage::ScreenKey;
use crate::sync::Arc;

/// Standard base64 with padding.
pub fn b64(bytes: &[u8]) -> Vec<u8> {
    const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = Vec::new();
    for c in bytes.chunks(3) {
        let n = (u32::from(c[0]) << 16)
            | (u32::from(*c.get(1).unwrap_or(&0)) << 8)
            | u32::from(*c.get(2).unwrap_or(&0));
        out.push(A[(n >> 18) as usize & 63]);
        out.push(A[(n >> 12) as usize & 63]);
        out.push(if c.len() > 1 {
            A[(n >> 6) as usize & 63]
        } else {
            b'='
        });
        out.push(if c.len() > 2 {
            A[n as usize & 63]
        } else {
            b'='
        });
    }
    out
}

/// The wire text of a reply, for assertions.
pub fn text(r: &KittyResponse) -> String {
    let mut out = Vec::new();
    r.encode(&mut out);
    String::from_utf8_lossy(&out).into_owned()
}

/// A store that keeps what it is given and evicts oldest first.
#[derive(Debug)]
pub struct FakeStore {
    /// Stored images, oldest first.
    pub images: Vec<Transmitted>,
    /// Ids that exist (stored, or occupied by the test).
    pub occupied: BTreeSet<u32>,
    /// What `store` answers.
    pub reply: KittyMessage,
}

impl Default for FakeStore {
    fn default() -> FakeStore {
        FakeStore {
            images: Vec::new(),
            occupied: BTreeSet::new(),
            reply: KittyMessage::Ok,
        }
    }
}

impl Evictor for FakeStore {
    fn evict_one(&mut self) -> Option<u64> {
        if self.images.is_empty() {
            return None;
        }
        let gone = self.images.remove(0);
        self.occupied.remove(&gone.ids.image_id);
        Some(gone.pixels.lease_bytes())
    }

    fn evictable_bytes(&self) -> u64 {
        self.images.iter().map(|t| t.pixels.lease_bytes()).sum()
    }
}

impl TransmitStore for FakeStore {
    fn id_in_use(&self, id: u32) -> bool {
        self.occupied.contains(&id)
    }

    fn store(&mut self, t: Transmitted, _meter: &mut WorkMeter) -> KittyMessage {
        self.occupied.insert(t.ids.image_id);
        self.images.push(t);
        self.reply
    }
}

/// A request sink that queues what it is given.
#[derive(Debug, Default)]
pub struct FakeRequests {
    /// Outstanding requests, oldest first.
    pub issued: Vec<(RequestId, Request)>,
    /// Next id to hand out.
    pub next: u64,
    /// Refuse every request.
    pub refuse: bool,
}

impl FakeRequests {
    /// Removes and returns the oldest request.
    pub fn take(&mut self) -> Option<(RequestId, Request)> {
        if self.issued.is_empty() {
            None
        } else {
            Some(self.issued.remove(0))
        }
    }
}

impl RequestSink for FakeRequests {
    fn issue(&mut self, r: Request) -> Issued {
        if self.refuse {
            return Issued::Refused;
        }
        self.next += 1;
        let id = RequestId(self.next);
        self.issued.push((id, r));
        Issued::Id(id)
    }
}

/// `Transfers` plus the fakes, driven one whole command at a time.
pub struct Loader {
    /// The shared pool.
    pub pool: Arc<GraphicsPool>,
    /// The pane's share.
    pub pane: Arc<PaneShare>,
    /// The loader under test.
    pub transfers: Transfers,
    /// The fake store.
    pub store: FakeStore,
    /// The fake request sink.
    pub requests: FakeRequests,
    /// The file-medium switch.
    pub mediums: FileMediums,
    /// Non-transmission commands the loader handed back.
    pub others: Vec<Command>,
    /// Every reply a step carried, in order.
    pub replies: Vec<KittyResponse>,
}

impl Loader {
    /// A loader on a private pool and pane.
    pub fn new(limits: &GraphicsLimits) -> Loader {
        Loader {
            pool: GraphicsPool::new(limits.pool_bytes()),
            pane: PaneShare::new(limits),
            transfers: Transfers::new(limits),
            store: FakeStore::default(),
            requests: FakeRequests::default(),
            mediums: FileMediums::Off,
            others: Vec::new(),
            replies: Vec::new(),
        }
    }

    fn note(&mut self, step: Step) -> Step {
        if let Step::Resolved(Some(r)) = &step {
            self.replies.push(*r);
        }
        step
    }

    /// One whole command: `control` is the text before `;`, `payload` the base64 after it.
    pub fn send(&mut self, control: &str, payload: &[u8]) -> Step {
        let mut cx = LoadCx {
            pool: &self.pool,
            pane: &self.pane,
            screen: ScreenKey::Primary,
            store: &mut self.store,
            inactive: None,
            mediums: self.mediums,
        };
        self.transfers
            .on_apc_bytes((control.len() + payload.len() + 1) as u64);
        self.transfers.begin_apc();
        let step = match self.transfers.start(control.as_bytes(), &mut cx) {
            Start::Stage(mut stage) => {
                match self.transfers.stage_data(&mut stage, payload, &mut cx) {
                    Ok(()) => self
                        .transfers
                        .end_chunk(*stage, &mut cx, &mut self.requests),
                    Err(fail) => Step::Resolved(self.transfers.refuse(&stage, fail)),
                }
            }
            Start::Reject(reply) => Step::Resolved(reply),
            Start::Other(command) => {
                self.others.push(command);
                Step::Resolved(None)
            }
            Start::Skip => Step::Resolved(None),
        };
        self.note(step)
    }

    /// Answers the oldest request, which must be a file read, with `answer`.
    pub fn answer_file(&mut self, id: RequestId, answer: FileAnswer) -> Step {
        let mut cx = LoadCx {
            pool: &self.pool,
            pane: &self.pane,
            screen: ScreenKey::Primary,
            store: &mut self.store,
            inactive: None,
            mediums: self.mediums,
        };
        let step = self
            .transfers
            .finish_file(id, answer, &mut cx, &mut self.requests);
        self.note(step)
    }

    /// Answers a decode request with `answer`.
    pub fn answer_decode(&mut self, id: RequestId, answer: DecodeAnswer) -> Step {
        let mut cx = LoadCx {
            pool: &self.pool,
            pane: &self.pane,
            screen: ScreenKey::Primary,
            store: &mut self.store,
            inactive: None,
            mediums: self.mediums,
        };
        let step = self
            .transfers
            .finish_decode(id, answer, &mut cx, &mut self.requests);
        self.note(step)
    }

    /// Cancels the pending request, if any, recording its reply.
    pub fn cancel(&mut self) -> Option<Option<KittyResponse>> {
        let result = self.transfers.cancel_pending();
        if let Some(Some(r)) = &result {
            self.replies.push(*r);
        }
        result
    }
}
