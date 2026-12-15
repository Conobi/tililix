//! A fake screen host and a `Rig` that feeds `KittyStreams` the way the parser does.

use super::fakes::{FakeRequests, FakeStore};
use crate::effects::RequestId;
use crate::graphics::budget::{GraphicsPool, PaneShare};
use crate::graphics::command::Command;
use crate::graphics::decode::DecodeAnswer;
use crate::graphics::limits::GraphicsLimits;
use crate::graphics::request::{FileAnswer, FileMediums, Step};
use crate::graphics::response::KittyResponse;
use crate::graphics::streams::{ApcCx, ApcHost, KittyStreams};
use crate::graphics::transfer::{LoadCx, Transfers};
use crate::parser::{Flow, StreamEvent, StreamKind, Terminator};
use crate::storage::ScreenKey;
use crate::sync::Arc;

/// The screen side of the loader: pool, pane, `Transfers`, a store, a switch for graphics.
pub struct Host {
    /// The shared pool.
    pub pool: Arc<GraphicsPool>,
    /// The pane's share.
    pub pane: Arc<PaneShare>,
    /// The loader state.
    pub transfers: Transfers,
    /// The fake store.
    pub store: FakeStore,
    /// The file-medium switch.
    pub mediums: FileMediums,
    /// Commands the machine handed to `exec_other`.
    pub others: Vec<Command>,
    /// `false` makes `parts()` answer `None` (graphics disabled).
    pub graphics_on: bool,
}

impl ApcHost for Host {
    fn parts(&mut self) -> Option<(&mut Transfers, LoadCx<'_>)> {
        if !self.graphics_on {
            return None;
        }
        Some((
            &mut self.transfers,
            LoadCx {
                pool: &self.pool,
                pane: &self.pane,
                screen: ScreenKey::Primary,
                store: &mut self.store,
                inactive: None,
                mediums: self.mediums,
            },
        ))
    }

    fn exec_other(&mut self, command: Command) -> Option<KittyResponse> {
        self.others.push(command);
        None
    }
}

/// `KittyStreams` over a `Host`, with the replies it produced.
pub struct Rig {
    /// The screen side.
    pub host: Host,
    /// The machine under test.
    pub streams: KittyStreams,
    /// The fake request sink.
    pub requests: FakeRequests,
    /// Every reply, in order.
    pub replies: Vec<KittyResponse>,
}

impl Rig {
    /// A rig with graphics on and file mediums off.
    pub fn new(limits: &GraphicsLimits) -> Rig {
        Rig {
            host: Host {
                pool: GraphicsPool::new(limits.pool_bytes()),
                pane: PaneShare::new(limits),
                transfers: Transfers::new(limits),
                store: FakeStore::default(),
                mediums: FileMediums::Off,
                others: Vec::new(),
                graphics_on: true,
            },
            streams: KittyStreams::new(limits),
            requests: FakeRequests::default(),
            replies: Vec::new(),
        }
    }

    /// One parser event.
    pub fn event(&mut self, event: StreamEvent<'_>) -> Flow {
        let replies = &mut self.replies;
        let mut push = |r: KittyResponse| replies.push(r);
        let mut cx = ApcCx {
            host: &mut self.host,
            requests: &mut self.requests,
            reply: &mut push,
        };
        self.streams.apc_event(event, &mut cx)
    }

    /// A whole APC as the parser would deliver it: `Begin`, the bytes after `G` in slices of
    /// `slice` (0 = one slice), `End`. Like the parser it stops at `AbortStream`.
    pub fn apc_sliced(&mut self, bytes: &[u8], slice: usize) -> Flow {
        let flow = self.event(StreamEvent::Begin(StreamKind::ApcKitty));
        if flow != Flow::Continue {
            return flow;
        }
        let size = if slice == 0 {
            bytes.len().max(1)
        } else {
            slice
        };
        for piece in bytes.chunks(size) {
            let flow = self.event(StreamEvent::Data(piece));
            if flow != Flow::Continue {
                return flow;
            }
        }
        self.event(StreamEvent::End(Terminator::St))
    }

    /// `control;payload` as one APC (no `;` when the payload is empty).
    pub fn apc(&mut self, control: &str, payload: &[u8]) -> Flow {
        let mut bytes = control.as_bytes().to_vec();
        if !payload.is_empty() {
            bytes.push(b';');
            bytes.extend_from_slice(payload);
        }
        self.apc_sliced(&bytes, 0)
    }

    /// Answers a file read.
    pub fn answer_file(&mut self, id: RequestId, answer: FileAnswer) -> Step {
        let (transfers, mut cx) = self.host.parts().expect("graphics on");
        let step = transfers.finish_file(id, answer, &mut cx, &mut self.requests);
        self.note(step)
    }

    /// Answers a decode job.
    pub fn answer_decode(&mut self, id: RequestId, answer: DecodeAnswer) -> Step {
        let (transfers, mut cx) = self.host.parts().expect("graphics on");
        let step = transfers.finish_decode(id, answer, &mut cx, &mut self.requests);
        self.note(step)
    }

    fn note(&mut self, step: Step) -> Step {
        if let Step::Resolved(Some(r)) = &step {
            self.replies.push(*r);
        }
        step
    }
}
