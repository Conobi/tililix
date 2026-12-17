//! A pane's graphics over any `ScreenPort`, as the facade will wire it.
#![allow(dead_code)]

use std::collections::BTreeMap;

use tililix_engine::graphics::budget::{GraphicsPool, WorkMeter};
use tililix_engine::graphics::limits::GraphicsLimits;
use tililix_engine::graphics::placement::{Anchored, ImageId, PlacementKey, PlacementSlot};
use tililix_engine::graphics::request::FileMediums;
use tililix_engine::graphics::resolve::ViewLocator;
use tililix_engine::graphics::response::KittyResponse;
use tililix_engine::graphics::rig::fakes::{b64, text, FakeRequests};
use tililix_engine::graphics::scanner::PlaceholderCell;
use tililix_engine::graphics::store::port::{Anchor, AnchorState, ScreenPort};
use tililix_engine::graphics::store::{GraphicsConfig, GraphicsState};
use tililix_engine::graphics::streams::{ApcCx, KittyStreams};
use tililix_engine::parser::{Flow, StreamEvent, StreamKind, Terminator};
use tililix_engine::storage::ScreenKey;

pub struct DEnv<S: ScreenPort> {
    pub cfg: GraphicsConfig,
    pub state: GraphicsState,
    pub scr: S,
    pub streams: KittyStreams,
    pub requests: FakeRequests,
    pub replies: Vec<KittyResponse>,
    pub meter: WorkMeter,
}

impl<S: ScreenPort> DEnv<S> {
    pub fn new(scr: S) -> DEnv<S> {
        DEnv::with_limits(scr, GraphicsLimits::default())
    }

    pub fn with_limits(scr: S, limits: GraphicsLimits) -> DEnv<S> {
        let limits = limits.validated().expect("valid limits");
        let cfg = GraphicsConfig::try_new(GraphicsPool::new(limits.pool_bytes()), limits)
            .expect("valid limits");
        DEnv {
            state: GraphicsState::new(&cfg, ScreenKey::Primary),
            streams: KittyStreams::new(&cfg.limits),
            meter: WorkMeter::new(&cfg.limits),
            requests: FakeRequests::default(),
            replies: Vec::new(),
            scr,
            cfg,
        }
    }

    pub fn apc(&mut self, bytes: &str) -> Flow {
        let mut host = self.state.host(&mut self.scr, None, FileMediums::Off);
        let replies = &mut self.replies;
        let mut push = |r: KittyResponse| replies.push(r);
        let mut cx = ApcCx {
            host: &mut host,
            requests: &mut self.requests,
            reply: &mut push,
        };
        let flow = self
            .streams
            .apc_event(StreamEvent::Begin(StreamKind::ApcKitty), &mut cx);
        if flow != Flow::Continue {
            return flow;
        }
        let flow = self
            .streams
            .apc_event(StreamEvent::Data(bytes.as_bytes()), &mut cx);
        if flow != Flow::Continue {
            return flow;
        }
        self.streams
            .apc_event(StreamEvent::End(Terminator::St), &mut cx)
    }

    /// `apc`, returning the wire text of the first reply ("" when none).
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

    /// `a=d,<keys>`; the reply text.
    pub fn d(&mut self, keys: &str) -> String {
        self.cmd(&format!("a=d,{keys}"))
    }

    /// The store's invariants and a pool whose books balance.
    pub fn check(&self) {
        self.state
            .store()
            .check_invariants()
            .expect("store invariants");
        assert_eq!(self.cfg.pool.accounting_errors(), 0, "accounting errors");
    }

    /// The key of the external placement `p` of image `image`.
    pub fn key(image: u32, p: u32) -> PlacementKey {
        PlacementKey {
            image: ImageId::new(image).expect("image id"),
            slot: PlacementSlot::External(p),
        }
    }

    /// The anchor of a fixed placement.
    pub fn anchor(&self, image: u32, p: u32) -> Option<Anchor> {
        match self
            .state
            .store()
            .placement(DEnv::<S>::key(image, p))?
            .anchored
        {
            Anchored::Fixed { anchor } => Some(anchor),
            _ => None,
        }
    }
}

/// A `ViewLocator` over a screen port: rows are line differences, columns are `Pos::off`.
pub struct TestView<'a, S: ScreenPort> {
    pub scr: &'a mut S,
    pub rows: u16,
    pub cols: u16,
    pub cell: (u32, u32),
    pub cells: BTreeMap<u16, Vec<PlaceholderCell>>,
    pub extra_epoch: u64,
    pub locates: u32,
}

impl<'a, S: ScreenPort> TestView<'a, S> {
    pub fn new(scr: &'a mut S, rows: u16, cols: u16, cell: (u32, u32)) -> TestView<'a, S> {
        TestView {
            scr,
            rows,
            cols,
            cell,
            cells: BTreeMap::new(),
            extra_epoch: 0,
            locates: 0,
        }
    }
}

impl<S: ScreenPort> ViewLocator for TestView<'_, S> {
    fn rows(&self) -> u16 {
        self.rows
    }
    fn cols(&self) -> u16 {
        self.cols
    }
    fn cell_px(&self) -> (u32, u32) {
        self.cell
    }
    fn epoch(&mut self) -> u64 {
        use std::fmt::Write as _;
        /// Folds formatted text into a 64-bit FNV-1a state without allocating.
        struct Fold(u64);
        impl std::fmt::Write for Fold {
            fn write_str(&mut self, s: &str) -> std::fmt::Result {
                for b in s.bytes() {
                    self.0 = (self.0 ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3);
                }
                Ok(())
            }
        }
        // The contract: the epoch changes whenever a placeholder cell could have changed.
        let mut fold = Fold(0xcbf2_9ce4_8422_2325);
        let _ = write!(fold, "{:?}", self.cells);
        let first = self.scr.pos_of_cell(0, 0).line.get();
        first.wrapping_add(self.extra_epoch).wrapping_add(fold.0)
    }
    fn locate(&mut self, a: Anchor) -> Option<(i32, u16)> {
        self.locates += 1;
        match self.scr.anchor_pos(a) {
            AnchorState::At(p) | AnchorState::Clamped(p) => {
                let first = self.scr.pos_of_cell(0, 0).line.get();
                let row = i64::try_from(p.line.get()).ok()? - i64::try_from(first).ok()?;
                Some((i32::try_from(row).ok()?, u16::try_from(p.off).ok()?))
            }
            AnchorState::Dropped(_) => None,
        }
    }
    fn placeholders(&self, row: u16, out: &mut Vec<PlaceholderCell>) {
        if let Some(cells) = self.cells.get(&row) {
            out.extend_from_slice(cells);
        }
    }
}
