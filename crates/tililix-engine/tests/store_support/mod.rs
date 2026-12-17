//! A pane's graphics as the facade will wire them: state, fake screen, APC machine.
#![allow(dead_code)]

use tililix_engine::graphics::budget::{Evictor, GraphicsPool};
use tililix_engine::graphics::limits::GraphicsLimits;
use tililix_engine::graphics::request::FileMediums;
use tililix_engine::graphics::response::KittyResponse;
use tililix_engine::graphics::rig::fakes::{b64, text, FakeRequests};
use tililix_engine::graphics::store::rig::FakeScreen;
use tililix_engine::graphics::store::{GraphicsConfig, GraphicsState};
use tililix_engine::graphics::streams::{ApcCx, KittyStreams};
use tililix_engine::parser::{Flow, StreamEvent, StreamKind, Terminator};
use tililix_engine::storage::ScreenKey;

/// One APC `G` (`control` or `control;payload`) fed to `state` on `scr` as the parser delivers
/// it (`Begin`, one `Data`, `End`). `inactive` is the other screen's evictor, when a test wants one.
pub fn feed(
    state: &mut GraphicsState,
    scr: &mut FakeScreen,
    inactive: Option<&mut dyn Evictor>,
    streams: &mut KittyStreams,
    requests: &mut FakeRequests,
    replies: &mut Vec<KittyResponse>,
    bytes: &str,
) -> Flow {
    // `&mut dyn` is invariant in its object bound: shorten it for the host's lifetime.
    let inactive = inactive.map(|e| e as &mut dyn Evictor);
    let mut host = state.host(scr, inactive, FileMediums::Off);
    let mut push = |r: KittyResponse| replies.push(r);
    let mut cx = ApcCx {
        host: &mut host,
        requests,
        reply: &mut push,
    };
    let flow = streams.apc_event(StreamEvent::Begin(StreamKind::ApcKitty), &mut cx);
    if flow != Flow::Continue {
        return flow;
    }
    let flow = streams.apc_event(StreamEvent::Data(bytes.as_bytes()), &mut cx);
    if flow != Flow::Continue {
        return flow;
    }
    streams.apc_event(StreamEvent::End(Terminator::St), &mut cx)
}

/// An opaque 16x16 RGBA image (1,024 bytes) under `id` on a state and screen `Env` does not own.
pub fn seed(state: &mut GraphicsState, scr: &mut FakeScreen, id: u32) {
    let payload = String::from_utf8(b64(&vec![9_u8; 16 * 16 * 4])).expect("ascii");
    let mut streams = KittyStreams::new(&GraphicsLimits::default());
    let apc = format!("a=t,f=32,s=16,v=16,i={id},q=2;{payload}");
    feed(
        state,
        scr,
        None,
        &mut streams,
        &mut FakeRequests::default(),
        &mut Vec::new(),
        &apc,
    );
}

pub struct Env {
    pub cfg: GraphicsConfig,
    pub state: GraphicsState,
    pub scr: FakeScreen,
    pub streams: KittyStreams,
    pub requests: FakeRequests,
    pub replies: Vec<KittyResponse>,
    /// Wire text of the first reply the newest `apc` produced ("" when none).
    pub last: String,
}

impl Env {
    /// A pane on a private pool (the pool is as large as `limits.pool_bytes()` says).
    pub fn new(limits: GraphicsLimits) -> Env {
        let limits = limits.validated().expect("valid limits");
        Env::on(
            GraphicsConfig::try_new(GraphicsPool::new(limits.pool_bytes()), limits)
                .expect("valid limits"),
        )
    }

    /// The primary screen of a pane on the pool of `cfg`.
    pub fn on(cfg: GraphicsConfig) -> Env {
        Env::on_screen(cfg, ScreenKey::Primary)
    }

    /// Screen `key` of a pane on the pool of `cfg` (two `Env`s on clones of one `cfg` share the
    /// pane's counters, like the two screens of a pane).
    pub fn on_screen(cfg: GraphicsConfig, key: ScreenKey) -> Env {
        Env {
            state: GraphicsState::new(&cfg, key),
            scr: FakeScreen::new(24, 80, (10, 20)),
            streams: KittyStreams::new(&cfg.limits),
            requests: FakeRequests::default(),
            replies: Vec::new(),
            last: String::new(),
            cfg,
        }
    }

    /// One APC `G` (`control` or `control;payload`) as the parser delivers it.
    pub fn apc(&mut self, bytes: &str) -> Flow {
        let before = self.replies.len();
        let (state, scr, streams) = (&mut self.state, &mut self.scr, &mut self.streams);
        let flow = feed(
            state,
            scr,
            None,
            streams,
            &mut self.requests,
            &mut self.replies,
            bytes,
        );
        self.last = self.replies.get(before).map(text).unwrap_or_default();
        flow
    }

    /// `apc` with the other screen's evictor (a `StateEvictor`, usually) as the first victim.
    pub fn apc_with(&mut self, inactive: &mut dyn Evictor, bytes: &str) -> Flow {
        let before = self.replies.len();
        let (state, scr, streams) = (&mut self.state, &mut self.scr, &mut self.streams);
        let flow = feed(
            state,
            scr,
            Some(inactive),
            streams,
            &mut self.requests,
            &mut self.replies,
            bytes,
        );
        self.last = self.replies.get(before).map(text).unwrap_or_default();
        flow
    }

    /// `apc`, returning the wire text of the first reply it produced ("" when none).
    pub fn cmd(&mut self, bytes: &str) -> String {
        let before = self.replies.len();
        self.apc(bytes);
        self.replies.get(before).map(text).unwrap_or_default()
    }

    /// An opaque `w` x `h` RGBA image under `id`, no reply.
    pub fn px(&mut self, id: u32, w: u32, h: u32) {
        let payload = String::from_utf8(b64(&vec![9_u8; (w * h * 4) as usize])).expect("ascii");
        self.apc(&format!("a=t,f=32,s={w},v={h},i={id},q=2;{payload}"));
    }

    /// `a=p,<keys>`; the reply text.
    pub fn p(&mut self, keys: &str) -> String {
        self.cmd(&format!("a=p,{keys}"))
    }

    /// `a=d,<keys>`; the reply text ("" unless refused).
    pub fn d(&mut self, keys: &str) -> String {
        self.cmd(&format!("a=d,{keys}"))
    }

    /// Fixed placements ids `(image, p)` that exist, sorted.
    pub fn placements(&self) -> Vec<(u32, u32)> {
        let mut out: Vec<(u32, u32)> = self
            .state
            .store()
            .placement_keys()
            .into_iter()
            .map(|k| {
                (
                    k.image.get(),
                    match k.slot {
                        tililix_engine::graphics::placement::PlacementSlot::External(n) => n,
                        tililix_engine::graphics::placement::PlacementSlot::Internal(n) => {
                            1_000_000 + n
                        }
                    },
                )
            })
            .collect();
        out.sort_unstable();
        out
    }

    /// The store's invariants, and a pool whose books balance.
    pub fn check(&self) {
        self.state
            .store()
            .check_invariants()
            .expect("store invariants");
        assert_eq!(self.cfg.pool.accounting_errors(), 0, "accounting errors");
    }
}
