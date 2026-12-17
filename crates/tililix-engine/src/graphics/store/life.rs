//! What happens to a screen's graphics outside APC commands.

use crate::graphics::response::KittyResponse;
use crate::graphics::store::port::{sink, AnchorEvent, AnchorState, ScreenPort};
use crate::graphics::store::state::GraphicsState;

impl GraphicsState {
    /// Consumes the events of anchors this store owns, in order: a dropped anchor removes its
    /// placement with its descendants, a moved or clamped one needs nothing (the anchor
    /// carries the position). Events of anchors it does not own stay in `events` for the
    /// facade's own anchor users.
    ///
    /// The caller passes only the events of this screen's own storage. An `Anchor` does not
    /// say which screen made it, so another screen's event with the same value would remove
    /// one of this store's placements.
    pub fn on_anchor_events(&mut self, events: &mut Vec<AnchorEvent>, scr: &mut dyn ScreenPort) {
        events.retain(|event| {
            let Some(key) = self.images.index.owner_of(event.anchor) else {
                return true;
            };
            if matches!(event.state, AnchorState::Dropped(_)) {
                self.images.remove_subtree(key, sink(&mut *scr));
            }
            false
        });
    }

    /// RIS or DECSTR-class reset: every image and placement goes, the loading transfer is
    /// aborted and a pending request is cancelled. Returns `Transfers::reset`'s cancel result
    /// (`Some(reply)` when a request was pending) for the facade to answer.
    pub fn reset(&mut self, scr: &mut dyn ScreenPort) -> Option<Option<KittyResponse>> {
        let cancel = self.transfers.reset();
        self.release(scr);
        cancel
    }

    /// Leaving the alternate screen (modes 47/1047/1049): frees everything it held, loading
    /// transfer included, so an idle alternate screen holds no lease. The primary screen is
    /// never released this way.
    pub fn release_all(&mut self, scr: &mut dyn ScreenPort) -> Option<Option<KittyResponse>> {
        let cancel = self.transfers.reset();
        self.release(scr);
        cancel
    }

    fn release(&mut self, scr: &mut dyn ScreenPort) {
        for id in self.images.ids() {
            self.images.remove_image(id, sink(&mut *scr));
        }
    }

    /// Sets the screen's byte limit (0 turns graphics off) and evicts until the screen fits.
    pub fn set_limit(&mut self, bytes: u64, scr: &mut dyn ScreenPort) {
        self.pane.set_screen_limit(self.screen, bytes);
        if bytes == 0 {
            // A disabled screen never runs `begin_apc` again: its unfinished upload would keep
            // its lease until a reset. A pending request stays with the host, which answers or
            // cancels it, and the answer is refused for lack of room.
            self.transfers.abort_load();
            self.release(scr);
            return;
        }
        while self.pane.screen_used(self.screen) > bytes {
            if self.images.evict_one(sink(&mut *scr)).is_none() {
                break;
            }
        }
    }
}
