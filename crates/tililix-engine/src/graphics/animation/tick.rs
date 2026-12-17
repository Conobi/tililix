//! The animation tick and the visibility feed.

use crate::graphics::placement::ImageId;
use crate::graphics::store::GraphicsState;

/// What one `tick` did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TickOutcome {
    /// A visible image changed its shown frame.
    pub advanced: bool,
    /// Absolute ms of the earliest next change among visible, running images.
    pub next_ms: Option<u64>,
    /// `store().mutations()` after the tick; the renderer repaints when it moved.
    pub generation: u64,
}

/// Ids accepted per `note_visible` call; the rest are ignored.
pub const MAX_VISIBLE_IDS: usize = 4096;

/// Frames one `note_visible` call may catch up over: a catch-up walks every frame of its image.
/// An image past the budget is left for the next call, so a scroll that reveals many long
/// animations costs a bounded amount per frame capture.
pub const CATCH_UP_FRAMES_MAX: usize = 4096;

impl GraphicsState {
    /// Advances every visible animated image whose frame is due at `now_ms`.
    pub fn tick(&mut self, now_ms: u64) -> TickOutcome {
        let store = &mut self.images;
        let visible = std::mem::take(&mut store.anims.visible);
        let mut advanced = false;
        let mut next: Option<u64> = None;
        for &id in &visible {
            let Some(step) = store
                .image_mut(id)
                .and_then(|i| i.anim.as_mut())
                .map(|a| a.step(now_ms))
            else {
                continue;
            };
            store.anims.stats.tick_steps = store.anims.stats.tick_steps.saturating_add(1);
            if step.moved {
                store.refresh_shown(id);
                store.touch();
                advanced = true;
            }
            if let Some(at) = step.next_at.filter(|at| *at > now_ms) {
                next = Some(next.map_or(at, |n| n.min(at)));
            }
        }
        store.anims.visible = visible;
        TickOutcome {
            advanced,
            next_ms: next,
            generation: store.mutations(),
        }
    }

    /// Replaces the set of visible animated images with those of `images` that have a
    /// placement, catching up the ones that just became visible, as many as
    /// [`CATCH_UP_FRAMES_MAX`] frames allow (the first one always). True when a catch-up changed
    /// a frame, or some images were left for the next call (which then has work to do).
    pub fn note_visible(&mut self, images: &[ImageId], now_ms: u64) -> bool {
        let store = &mut self.images;
        let mut next = std::collections::BTreeSet::new();
        for &id in images.iter().take(MAX_VISIBLE_IDS) {
            let animated = store
                .image(id)
                .is_some_and(|i| i.anim.is_some() && i.placements() > 0);
            if animated {
                next.insert(id);
            }
        }
        let mut changed = false;
        let mut spent = 0_usize;
        let mut deferred = Vec::new();
        for &id in &next {
            if store.anims.visible.contains(&id) {
                continue;
            }
            let cost = store.image(id).map_or(0, |i| i.frame_count());
            if spent > 0 && spent.saturating_add(cost) > CATCH_UP_FRAMES_MAX {
                deferred.push(id);
                continue;
            }
            spent = spent.saturating_add(cost);
            store.anims.stats.catch_ups = store.anims.stats.catch_ups.saturating_add(1);
            let moved = store
                .image_mut(id)
                .and_then(|i| i.anim.as_mut())
                .is_some_and(|a| a.catch_up(now_ms));
            if moved {
                store.refresh_shown(id);
                store.touch();
                changed = true;
            }
        }
        for id in &deferred {
            next.remove(id);
        }
        store.anims.stats.catch_ups_deferred = store
            .anims
            .stats
            .catch_ups_deferred
            .saturating_add(deferred.len() as u64);
        if !deferred.is_empty() {
            store.touch();
            changed = true;
        }
        store.anims.visible = next;
        changed
    }
}
