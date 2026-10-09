//! The pane's presentation textures: at most three, each back in the pool only once GDK
//! released it, so a texture is never redrawn while GSK may still sample it.

use crate::gl::targets::PresentTexture;
use crate::gl::Gl;
use crate::types::{FrameStats, PresentMode, RenderError, TargetId};

/// Textures per pane: one shown, one in flight, one being drawn.
pub(super) const POOL_CAPACITY: usize = 3;

struct Slot {
    texture: PresentTexture,
    held: bool,
}

/// Presentation textures of one pane; `held` ones belong to GDK until `release`.
#[derive(Default)]
pub(super) struct Pool {
    slots: Vec<Slot>,
    /// First tag tried for the next texture: with the GL name it tells a stale release from a
    /// new texture.
    next_tag: u8,
    /// Textures of a lost context; their releases must make no GL call.
    lost: Vec<TargetId>,
}

impl Pool {
    /// A free texture of `size_px` in `mode`'s format, allocating while fewer than three exist.
    /// Free textures of another size or format are deleted first; `PoolExhausted` when GDK
    /// holds all three.
    pub(super) fn acquire(
        &mut self,
        gl: &Gl,
        size_px: (u32, u32),
        mode: PresentMode,
        stats: &mut FrameStats,
    ) -> Result<TargetId, RenderError> {
        let (stale, slots): (Vec<Slot>, Vec<Slot>) = self
            .slots
            .drain(..)
            .partition(|s| !s.held && (s.texture.size_px() != size_px || s.texture.mode() != mode));
        self.slots = slots;
        stale.into_iter().for_each(|s| s.texture.delete(gl));
        if let Some(slot) = self.slots.iter().find(|s| !s.held) {
            return Ok(slot.texture.id());
        }
        if self.slots.len() >= POOL_CAPACITY {
            return Err(RenderError::PoolExhausted);
        }
        // A tag no live or lost texture carries: GL names come back after a delete or a new
        // context, and the u8 tag wraps, but (name, tag) never matches a texture still known.
        let tag = free_tag(self.next_tag, |t| {
            self.slots.iter().any(|s| s.texture.id().slot == t)
                || self.lost.iter().any(|l| l.slot == t)
        });
        let texture = PresentTexture::with_mode(gl, size_px, tag, mode)?;
        self.next_tag = tag.wrapping_add(1);
        stats.texture_allocations += 1;
        stats.texture_bytes_allocated += texture.bytes();
        let id = texture.id();
        self.slots.push(Slot {
            texture,
            held: false,
        });
        Ok(id)
    }

    /// The pool texture `id`, held or free.
    pub(super) fn texture(&self, id: TargetId) -> Option<&PresentTexture> {
        self.slots
            .iter()
            .find(|s| s.texture.id() == id)
            .map(|s| &s.texture)
    }

    /// GDK owns `id` until its release callback fires.
    pub(super) fn hold(&mut self, id: TargetId) {
        if let Some(slot) = self.slots.iter_mut().find(|s| s.texture.id() == id) {
            slot.held = true;
        }
    }

    /// Back from GDK: free when `keep` accepts it, deleted otherwise. False for an unknown id.
    pub(super) fn release(
        &mut self,
        gl: &Gl,
        id: TargetId,
        keep: impl Fn(&PresentTexture) -> bool,
    ) -> bool {
        let Some(i) = self.slots.iter().position(|s| s.texture.id() == id) else {
            return false;
        };
        if keep(&self.slots[i].texture) {
            self.slots[i].held = false;
        } else {
            self.slots.swap_remove(i).texture.delete(gl);
        }
        true
    }

    /// Deletes every texture GDK does not hold, except `keep`.
    pub(super) fn delete_free(&mut self, gl: &Gl, keep: Option<TargetId>) {
        let (gone, slots): (Vec<Slot>, Vec<Slot>) = self
            .slots
            .drain(..)
            .partition(|s| !s.held && Some(s.texture.id()) != keep);
        self.slots = slots;
        gone.into_iter().for_each(|s| s.texture.delete(gl));
    }

    /// Hands every remaining texture to the caller (pane destroyed: these are still lent to
    /// GDK; the caller deletes each when GDK releases it).
    pub(super) fn take_all(&mut self) -> Vec<PresentTexture> {
        self.slots.drain(..).map(|s| s.texture).collect()
    }

    /// Forgets every texture without a GL call (context lost). Only lent textures will see a
    /// release, so only they are remembered as lost.
    pub(super) fn forget(&mut self) {
        self.lost.extend(
            self.slots
                .drain(..)
                .filter(|s| s.held)
                .map(|s| s.texture.id()),
        );
    }

    /// True, once, for a texture forgotten by `forget`.
    pub(super) fn take_lost(&mut self, id: TargetId) -> bool {
        let Some(i) = self.lost.iter().position(|&l| l == id) else {
            return false;
        };
        self.lost.swap_remove(i);
        true
    }

    /// Textures in the pool, held or free.
    pub(super) fn count(&self) -> u32 {
        u32::try_from(self.slots.len()).unwrap_or(u32::MAX)
    }

    /// GPU bytes of the pool's textures.
    pub(super) fn bytes(&self) -> u64 {
        self.slots.iter().map(|s| s.texture.bytes()).sum()
    }
}

/// The first tag from `start` on (wrapping) that `taken` rejects; `start` itself when all
/// 256 are taken (more lost textures than a pane ever holds: logged).
fn free_tag(start: u8, taken: impl Fn(u8) -> bool) -> u8 {
    let tag = (0..=u8::MAX)
        .map(|step| start.wrapping_add(step))
        .find(|&t| !taken(t));
    tag.unwrap_or_else(|| {
        log::warn!("every presentation texture tag is in use; reusing {start}");
        start
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_free_tag_skips_every_tag_in_use() {
        assert_eq!(free_tag(5, |t| t == 5 || t == 6), 7);
        assert_eq!(free_tag(255, |t| t == 255), 0, "wraps past 255");
        assert_eq!(free_tag(3, |_| false), 3);
    }

    #[test]
    fn a_free_tag_exists_while_fewer_than_256_are_taken() {
        let taken: Vec<u8> = (0..=254).collect();
        assert_eq!(free_tag(0, |t| taken.contains(&t)), 255);
    }
}
