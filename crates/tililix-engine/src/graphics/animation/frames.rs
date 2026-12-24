//! `a=f`: load a frame into an image, creating one or editing one.

use crate::graphics::animation::{Animation, Frame, FrameReply, DEFAULT_GAP_MS};
use crate::graphics::budget::{cost, ChargeKind, Charger, Evictor, Lease, PixelBuf, WorkMeter};
use crate::graphics::command::{Composition, FrameLoad};
use crate::graphics::compose::{blit, fill, Mode};
use crate::graphics::kernels::{pixel_charge, rect_in_bounds};
use crate::graphics::placement::ImageId;
use crate::graphics::response::{InvalWhat, KittyMessage, NoEntWhat, NoSpaceWhat};
use crate::graphics::store::evict::StoreEvictor;
use crate::graphics::store::port::{sink, ScreenPort};
use crate::graphics::store::ImageStore;
use crate::graphics::transfer::{Purpose, Transmitted};
use crate::sync::Arc;

#[derive(Clone, Copy)]
enum Target {
    Create,
    Edit(usize),
}

/// The image `i` or `I` names; `I` picks the newest image with that number.
pub(crate) fn resolve(
    store: &ImageStore,
    image_id: u32,
    image_number: u32,
) -> Result<ImageId, KittyMessage> {
    if let Some(id) = ImageId::new(image_id) {
        return if store.contains(id) {
            Ok(id)
        } else {
            Err(KittyMessage::NoEnt(NoEntWhat::Image))
        };
    }
    if image_number != 0 {
        return store
            .newest_with_number(image_number)
            .ok_or(KittyMessage::NoEnt(NoEntWhat::Image));
    }
    Err(KittyMessage::Inval(InvalWhat::IdOrNumberRequired))
}

/// A frame transmission reached the store: applies it and names the answer.
pub(crate) fn store_frame(
    store: &mut ImageStore,
    scr: &mut dyn ScreenPort,
    t: Transmitted,
    meter: &mut WorkMeter,
) -> KittyMessage {
    let Purpose::Frame(load) = t.purpose else {
        return KittyMessage::Inval(InvalWhat::InvalidData);
    };
    match apply(store, scr, t, &load, meter) {
        Ok(()) => KittyMessage::Ok,
        Err(message) => message,
    }
}

/// `z` of a new frame: positive is the gap, negative is gapless, zero the default.
fn create_gap(z: i32) -> u32 {
    match z {
        0 => DEFAULT_GAP_MS,
        z => u32::try_from(z).unwrap_or(0),
    }
}

/// `z` of an edit: zero leaves the gap alone.
fn edit_gap(z: i32) -> Option<u32> {
    (z != 0).then(|| u32::try_from(z).unwrap_or(0))
}

/// Validates, pays, then mutates; a refusal returns before anything changed.
fn apply(
    store: &mut ImageStore,
    scr: &mut dyn ScreenPort,
    t: Transmitted,
    load: &FrameLoad,
    meter: &mut WorkMeter,
) -> Result<(), KittyMessage> {
    let id = resolve(store, t.ids.image_id, t.ids.image_number)?;
    let Some((iw, ih, count)) = store.dims(id) else {
        return Err(KittyMessage::NoEnt(NoEntWhat::Image));
    };
    let target = match usize::try_from(load.edit_frame) {
        Ok(r) if (1..=count).contains(&r) => Target::Edit(r.saturating_sub(1)),
        _ => Target::Create,
    };
    let creates = matches!(target, Target::Create);
    let cap = usize::try_from(store.limits.frames()).unwrap_or(usize::MAX);
    if creates && count >= cap {
        return Err(KittyMessage::NoSpace(NoSpaceWhat::Frames));
    }
    if !rect_in_bounds(load.x, load.y, t.width, t.height, iw, ih) {
        return Err(KittyMessage::Inval(InvalWhat::FrameDimensions));
    }
    let base = if creates && load.create_frame != 0 {
        match usize::try_from(load.create_frame) {
            Ok(c) if (1..=count).contains(&c) => Some(c.saturating_sub(1)),
            _ => return Err(KittyMessage::Inval(InvalWhat::BaseFrame)),
        }
    } else {
        None
    };
    let mode = match load.composition {
        Composition::Overwrite => Mode::Overwrite,
        Composition::AlphaBlend => Mode::Blend,
    };
    let whole = load.x == 0 && load.y == 0 && t.width == iw && t.height == ih;
    let clear_background = creates && base.is_none() && load.background[3] == 0;
    let adopt = whole && (mode == Mode::Overwrite || clear_background);
    let slot_edit = match target {
        Target::Edit(i) => Some(i),
        Target::Create => None,
    };
    let in_place = slot_edit.is_some_and(|i| store.frame_unique(id, i));
    let copy = !adopt && !in_place;
    let block = u64::from(t.width).saturating_mul(u64::from(t.height));
    let plane = u64::from(iw).saturating_mul(u64::from(ih));
    let limit = store.limits.compose_pixels();
    if !adopt && (block > limit || (copy && plane > limit)) {
        return Err(KittyMessage::Inval(InvalWhat::RectTooLarge));
    }
    let unit = if mode == Mode::Blend {
        cost::BLEND_PIXEL
    } else {
        cost::COPY_PIXEL
    };
    // The base-plane copy is the main meter's (a small rectangle over a huge image is the
    // amplification it guards); the per-pixel blend or copy of the frame's own block is paid
    // from the frame-work pool, which the bytes of frame data earn at a rate a flat-colour GIF
    // frame fits in. Without it every frame of a large animation after the first was refused.
    let (work, block_work) = if adopt {
        (cost::NODE, 0)
    } else if copy {
        (
            plane.saturating_mul(cost::COPY_PIXEL),
            block.saturating_mul(unit),
        )
    } else {
        (0, block.saturating_mul(unit))
    };
    if !meter.spend_frame(work, block_work) {
        return Err(KittyMessage::Busy);
    }
    let new_buf: Arc<PixelBuf> = if adopt {
        Arc::new(t.pixels)
    } else if copy {
        let len = usize::try_from(plane.saturating_mul(4)).map_err(|_| KittyMessage::NoMem)?;
        let mut buf = Vec::new();
        buf.try_reserve_exact(len)
            .map_err(|_| KittyMessage::NoMem)?;
        let kind = if creates {
            ChargeKind::Pixels
        } else {
            ChargeKind::FrameCopy
        };
        let lease = charge_with(store, scr, None, id, pixel_charge(iw, ih), kind)?;
        match base.or(slot_edit) {
            Some(src) => {
                if let Some(bytes) = store.frame_bytes(id, src) {
                    buf.extend_from_slice(bytes);
                }
            }
            None => {
                buf.resize(len, 0); // within the reserved capacity
                fill(&mut buf, load.background);
            }
        }
        let _ = blit(
            &mut buf,
            iw,
            (load.x, load.y),
            &t.pixels.bytes,
            t.width,
            (0, 0),
            (t.width, t.height),
            mode,
        );
        let held = lease.bytes();
        let pixels =
            PixelBuf::new(buf.into_boxed_slice(), lease).map_err(|_| KittyMessage::NoMem)?;
        if !creates {
            let stats = &mut store.anims.stats;
            stats.frame_copies = stats.frame_copies.saturating_add(1);
            stats.frame_copy_bytes = stats.frame_copy_bytes.saturating_add(held);
        }
        Arc::new(pixels)
    } else {
        let Some(i) = slot_edit else {
            return Err(KittyMessage::Inval(InvalWhat::InvalidData));
        };
        store.edit_frame_in_place(id, i, |px| {
            let _ = blit(
                px,
                iw,
                (load.x, load.y),
                &t.pixels.bytes,
                t.width,
                (0, 0),
                (t.width, t.height),
                mode,
            );
        });
        finish(store, id, i, edit_gap(load.gap_ms));
        return Ok(());
    };
    if adopt {
        let stats = &mut store.anims.stats;
        stats.frame_moves = stats.frame_moves.saturating_add(1);
    }
    match slot_edit {
        Some(i) => {
            store.replace_frame(id, i, new_buf);
            finish(store, id, i, edit_gap(load.gap_ms));
        }
        None => {
            // At most `limits.frames()` entries of a few bytes: the one growth that is not
            // reserved first, bounded by the cap checked above.
            let slot = store.push_frame(id, new_buf, create_gap(load.gap_ms));
            finish(store, id, slot, None);
        }
    }
    Ok(())
}

/// The state change shared by every successful `a=f`: gap, clock, repaint, reply number.
fn finish(store: &mut ImageStore, id: ImageId, slot: usize, gap: Option<u32>) {
    let mut shown = false;
    if let Some(a) = store.image_mut(id).and_then(|i| i.anim.as_mut()) {
        if let Some(g) = gap {
            a.set_gap_ms(slot, g);
        }
        if slot == a.current() {
            a.restart();
            shown = true;
        }
    }
    if shown {
        store.touch();
    }
    store.anims.frame_reply = Some(FrameReply {
        image: id,
        frame: u32::try_from(slot.saturating_add(1)).unwrap_or(u32::MAX),
    });
}

/// A lease of `bytes` for an edit of `image`, which no eviction may touch. `inactive` is the
/// other screen's evictor, tried first.
pub(crate) fn charge_with(
    store: &mut ImageStore,
    scr: &mut dyn ScreenPort,
    inactive: Option<&mut dyn Evictor>,
    image: ImageId,
    bytes: u64,
    kind: ChargeKind,
) -> Result<Lease, KittyMessage> {
    let (pool, pane, screen) = (
        Arc::clone(&store.pool),
        Arc::clone(&store.pane),
        store.screen,
    );
    let saved = store.pins;
    store.pins = [Some(image), None];
    let result = {
        let mut active = StoreEvictor {
            store: &mut *store,
            anchors: sink(&mut *scr),
        };
        let inactive = inactive.map(|e| e as &mut dyn Evictor);
        let mut charger = Charger::new(&pool, &pane, screen, &mut active, inactive);
        charger.charge(bytes, kind)
    };
    store.pins = saved;
    result.map_err(|_| KittyMessage::NoSpace(NoSpaceWhat::Frames))
}

impl ImageStore {
    /// Width, height and frame count of `id`.
    pub(crate) fn dims(&self, id: ImageId) -> Option<(u32, u32, usize)> {
        let image = self.image(id)?;
        let d = image.data();
        Some((d.width, d.height, image.frame_count()))
    }

    /// Whether frame `i` is held by nobody but the image, so an edit may write in place.
    /// The shown frame never is (`Image.data` holds it too).
    pub(crate) fn frame_unique(&mut self, id: ImageId, i: usize) -> bool {
        self.image_mut(id)
            .and_then(|im| im.anim.as_mut())
            .and_then(|a| a.frames.get_mut(i))
            .is_some_and(|f| Arc::get_mut(&mut f.buf).is_some())
    }

    /// Frame `i`'s buffer, shared (not a copy of the pixels).
    pub(crate) fn frame_arc(&self, id: ImageId, i: usize) -> Option<Arc<PixelBuf>> {
        let image = self.image(id)?;
        match &image.anim {
            Some(a) => a.frames.get(i).map(|f| Arc::clone(&f.buf)),
            None => (i == 0).then(|| Arc::clone(&image.data().rgba)),
        }
    }

    /// Pixels of frame `i`.
    pub(crate) fn frame_bytes(&self, id: ImageId, i: usize) -> Option<&[u8]> {
        let image = self.image(id)?;
        match &image.anim {
            Some(a) => a.frames.get(i).map(|f| &*f.buf.bytes),
            None => (i == 0).then(|| &*image.data().rgba.bytes),
        }
    }

    /// Runs `edit` on frame `i`'s pixels when it is unshared; false (nothing run) otherwise.
    pub(crate) fn edit_frame_in_place(
        &mut self,
        id: ImageId,
        i: usize,
        edit: impl FnOnce(&mut [u8]),
    ) -> bool {
        let Some(frame) = self
            .image_mut(id)
            .and_then(|im| im.anim.as_mut())
            .and_then(|a| a.frames.get_mut(i))
        else {
            return false;
        };
        match Arc::get_mut(&mut frame.buf) {
            Some(pixels) => {
                edit(&mut pixels.bytes);
                true
            }
            None => false,
        }
    }

    /// Gives a still image its one-frame animation (frame 1 is the image's own pixels).
    pub(crate) fn ensure_anim(&mut self, id: ImageId) {
        if let Some(image) = self.image_mut(id) {
            if image.anim.is_none() {
                let root = Arc::clone(&image.data.rgba);
                image.anim = Some(Box::new(Animation::new(root)));
            }
        }
    }

    /// Swaps frame `i`'s pixels for `new` and moves the byte account by the difference; the
    /// shown frame also refreshes `Image.data` and restarts its timer.
    pub(crate) fn replace_frame(&mut self, id: ImageId, i: usize, new: Arc<PixelBuf>) {
        self.ensure_anim(id);
        let (added, freed, shown) = {
            let Some(a) = self.image_mut(id).and_then(|im| im.anim.as_mut()) else {
                return;
            };
            let current = a.current();
            let Some(f) = a.frames.get_mut(i) else {
                return;
            };
            let added = new.lease_bytes();
            let freed = f.buf.lease_bytes();
            f.buf = new;
            if i == current {
                a.restart();
            }
            (added, freed, i == current)
        };
        self.adjust_bytes(added, freed);
        if shown {
            self.refresh_shown(id);
            self.touch();
        }
    }

    /// Appends a frame and returns its index.
    pub(crate) fn push_frame(&mut self, id: ImageId, buf: Arc<PixelBuf>, gap_ms: u32) -> usize {
        self.ensure_anim(id);
        let added = buf.lease_bytes();
        let slot = match self.image_mut(id).and_then(|im| im.anim.as_mut()) {
            Some(a) => a.push(Frame { buf, gap_ms }),
            None => return 0,
        };
        self.adjust_bytes(added, 0);
        slot
    }
}
