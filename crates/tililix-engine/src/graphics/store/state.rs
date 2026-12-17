//! One screen's graphics state: the loader, the image store and the limits.

use crate::graphics::budget::{Evictor, GraphicsPool, PaneShare};
use crate::graphics::limits::{GraphicsLimits, LimitsError};
use crate::graphics::request::FileMediums;
use crate::graphics::response::KittyResponse;
use crate::graphics::store::host::{ScreenHost, StoreView};
use crate::graphics::store::images::ImageStore;
use crate::graphics::store::port::{AnchorSink, ScreenPort};
use crate::graphics::transfer::Transfers;
use crate::storage::ScreenKey;
use crate::sync::Arc;

/// What a pane's graphics share: the process pool, the pane's counters and the limits.
#[derive(Clone, Debug)]
pub struct GraphicsConfig {
    /// The process-wide pool.
    pub pool: Arc<GraphicsPool>,
    /// The pane's counters, shared by both of its screens.
    pub pane: Arc<PaneShare>,
    /// Every limit.
    pub limits: GraphicsLimits,
}

impl GraphicsConfig {
    /// A config for one pane on `pool`, with fresh pane counters, after checking `limits`.
    pub fn try_new(
        pool: Arc<GraphicsPool>,
        limits: GraphicsLimits,
    ) -> Result<GraphicsConfig, LimitsError> {
        Ok(GraphicsConfig::new(pool, limits.validated()?))
    }

    /// A config for one pane on `pool`, with fresh pane counters. `limits` must come from
    /// [`GraphicsLimits::validated`]; a host builds its config with [`GraphicsConfig::try_new`].
    pub fn new(pool: Arc<GraphicsPool>, limits: GraphicsLimits) -> GraphicsConfig {
        let pane = PaneShare::new(&limits);
        GraphicsConfig { pool, pane, limits }
    }
}

/// A snapshot of the store's size and counters.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct GraphicsUsage {
    /// Images stored.
    pub images: usize,
    /// Placements stored.
    pub placements: usize,
    /// Bytes the store holds (pixels and placement charges).
    pub bytes: u64,
    /// Commands that changed the store.
    pub mutations: u64,
    /// Images evicted by charges.
    pub evictions: u64,
    /// Eviction-index entries inspected by evictions.
    pub evict_steps: u64,
}

/// The graphics of one screen. `Send`, not `Sync`.
#[derive(Debug)]
pub struct GraphicsState {
    pub(crate) transfers: Transfers,
    pub(crate) images: ImageStore,
    pub(super) pool: Arc<GraphicsPool>,
    pub(super) pane: Arc<PaneShare>,
    pub(crate) screen: ScreenKey,
    pub(crate) view: crate::graphics::resolve::ViewState,
}

impl GraphicsState {
    /// An empty state for `screen` of the pane `cfg` describes.
    pub fn new(cfg: &GraphicsConfig, screen: ScreenKey) -> GraphicsState {
        GraphicsState {
            transfers: Transfers::new(&cfg.limits),
            images: ImageStore::new(&cfg.pool, &cfg.pane, screen, cfg.limits.clone()),
            pool: Arc::clone(&cfg.pool),
            pane: Arc::clone(&cfg.pane),
            screen,
            view: Default::default(),
        }
    }

    /// The host for one APC event on this screen: `scr` is its port, `inactive` the other
    /// screen's evictor (`StateEvictor`), `mediums` the file-medium switch. A screen whose
    /// limit is 0 has graphics off: its host skips every stream. Pass `Some(&mut evictor)` at
    /// the call site (`&mut dyn` is invariant in its object bound: a stored `Option<&mut dyn
    /// Evictor>` needs `.map(|e| e as &mut dyn Evictor)` first).
    pub fn host<'a>(
        &'a mut self,
        scr: &'a mut dyn ScreenPort,
        inactive: Option<&'a mut dyn Evictor>,
        mediums: FileMediums,
    ) -> ScreenHost<'a> {
        let enabled = self.pane.screen_limit(self.screen) > 0;
        let GraphicsState {
            transfers,
            images,
            pool,
            pane,
            screen,
            ..
        } = self;
        ScreenHost {
            transfers,
            view: StoreView::new(images, scr),
            pool,
            pane,
            screen: *screen,
            inactive,
            mediums,
            enabled,
        }
    }

    /// The store, read-only.
    pub fn store(&self) -> &ImageStore {
        &self.images
    }

    /// The loader state, read-only.
    pub fn transfers(&self) -> &Transfers {
        &self.transfers
    }

    /// The loader state (work meter, counters).
    pub fn transfers_mut(&mut self) -> &mut Transfers {
        &mut self.transfers
    }

    /// Ages a loading transfer by `n` bytes of input (the facade's whole feed).
    pub fn note_input(&mut self, n: u64) {
        self.transfers.note_input(n);
    }

    /// Takes back input a suspended feed did not consume.
    pub fn forget_input(&mut self, n: u64) {
        self.transfers.forget_input(n);
    }

    /// Drops an unfinished chunked transfer (screen switch, foreground change).
    pub fn abort_load(&mut self) {
        self.transfers.abort_load();
    }

    /// Cancels the pending file read or decode; see `Transfers::cancel_pending`.
    pub fn cancel_pending(&mut self) -> Option<Option<KittyResponse>> {
        self.transfers.cancel_pending()
    }

    /// Evicts one image in the order of the memory model, for a `Charger` of the other screen.
    pub fn evict_one(&mut self, anchors: &mut dyn AnchorSink) -> Option<u64> {
        self.images.evict_one(anchors)
    }

    /// What `evict_one` can free at most (everything but the pinned images).
    pub fn evictable_bytes(&self) -> u64 {
        self.images.evictable_bytes()
    }

    /// Sizes and counters.
    pub fn usage(&self) -> GraphicsUsage {
        let stats = self.images.stats();
        GraphicsUsage {
            images: self.images.len(),
            placements: self.images.placement_count(),
            bytes: self.images.bytes(),
            mutations: self.images.mutations(),
            evictions: stats.evictions,
            evict_steps: stats.evict_steps,
        }
    }
}
