//! The store as an `Evictor`: over a store and the anchor sink of its screen.

use crate::graphics::budget::Evictor;
use crate::graphics::store::images::ImageStore;
use crate::graphics::store::port::AnchorSink;
use crate::graphics::store::state::GraphicsState;

/// An `ImageStore` and its screen's sink as the evictor of a charge.
pub(crate) struct StoreEvictor<'a> {
    pub(crate) store: &'a mut ImageStore,
    pub(crate) anchors: &'a mut dyn AnchorSink,
}

impl Evictor for StoreEvictor<'_> {
    fn evict_one(&mut self) -> Option<u64> {
        self.store.evict_one(&mut *self.anchors)
    }

    fn evictable_bytes(&self) -> u64 {
        self.store.evictable_bytes()
    }
}

/// The other screen's state with the sink of its own screen, as the inactive evictor of a
/// charge on this one.
pub struct StateEvictor<'a> {
    state: &'a mut GraphicsState,
    anchors: &'a mut dyn AnchorSink,
}

impl<'a> StateEvictor<'a> {
    /// `anchors` must be the port of the screen `state` belongs to.
    pub fn new(state: &'a mut GraphicsState, anchors: &'a mut dyn AnchorSink) -> StateEvictor<'a> {
        StateEvictor { state, anchors }
    }
}

impl Evictor for StateEvictor<'_> {
    fn evict_one(&mut self) -> Option<u64> {
        self.state.evict_one(&mut *self.anchors)
    }

    fn evictable_bytes(&self) -> u64 {
        self.state.evictable_bytes()
    }
}
