//! `a=a`, `a=c` and `d=f`/`d=F`.

use crate::graphics::animation::frames::{charge_with, resolve};
use crate::graphics::animation::PlayState;
use crate::graphics::budget::{cost, ChargeKind, Evictor, Lease, PixelBuf, WorkMeter};
use crate::graphics::command::{
    AnimationAction, AnimationControl, Compose, Composition, Delete, DeleteTarget,
};
use crate::graphics::compose::{blit, blit_within, plan_compose, ComposePlan, Mode};
use crate::graphics::kernels::pixel_charge;
use crate::graphics::placement::ImageId;
use crate::graphics::response::{InvalWhat, KittyMessage, NoEntWhat};
use crate::graphics::store::port::{sink, ScreenPort};
use crate::graphics::store::ImageStore;
use crate::sync::Arc;

/// `a=a`: stop, run, choose the shown frame, set a gap, set the loop count.
pub(crate) fn animate(store: &mut ImageStore, c: &AnimationControl) -> KittyMessage {
    let id = match resolve(store, c.image_id, c.image_number) {
        Ok(id) => id,
        Err(message) => return message,
    };
    // libghostty creates the animation record on any `a=a`, so a gap, state or loop count sent
    // before the first frame is kept.
    store.ensure_anim(id);
    let Some(anim) = store.image_mut(id).and_then(|im| im.anim.as_mut()) else {
        return KittyMessage::Ok;
    };
    let count = anim.len();
    let r = usize::try_from(c.frame).unwrap_or(usize::MAX);
    if c.gap_ms != 0 && (1..=count).contains(&r) {
        anim.set_gap(r.saturating_sub(1), c.gap_ms);
    }
    let before = anim.state();
    match c.action {
        AnimationAction::Stop => anim.set_state(PlayState::Stopped),
        AnimationAction::RunWait => anim.set_state(PlayState::Loading),
        AnimationAction::Run => anim.set_state(PlayState::Running),
        AnimationAction::Invalid => {}
    }
    let state_changed = anim.state() != before;
    if c.loops != 0 {
        anim.set_max_loops(c.loops.saturating_sub(1));
    }
    let want = usize::try_from(c.current_frame).unwrap_or(usize::MAX);
    let shown = (1..=count).contains(&want) && want.saturating_sub(1) != anim.current();
    if shown {
        anim.set_current(want.saturating_sub(1));
        store.refresh_shown(id);
    }
    if shown || state_changed {
        store.touch();
    }
    KittyMessage::Ok
}

fn frame_index(n: u32, count: usize) -> Option<usize> {
    let n = usize::try_from(n).ok()?;
    (1..=count).contains(&n).then(|| n.saturating_sub(1))
}

/// `a=c`: the message and the image id the reply names.
pub(crate) fn compose(
    store: &mut ImageStore,
    scr: &mut dyn ScreenPort,
    inactive: Option<&mut dyn Evictor>,
    c: &Compose,
    meter: &mut WorkMeter,
) -> (KittyMessage, u32) {
    let id = match resolve(store, c.image_id, c.image_number) {
        Ok(id) => id,
        Err(message) => return (message, c.image_id),
    };
    let message = match compose_inner(store, scr, inactive, id, c, meter) {
        Ok(()) => KittyMessage::Ok,
        Err(message) => message,
    };
    (message, id.get())
}

/// Order: frames, rectangles, work, charge, allocation, then the infallible write.
fn compose_inner(
    store: &mut ImageStore,
    scr: &mut dyn ScreenPort,
    inactive: Option<&mut dyn Evictor>,
    id: ImageId,
    c: &Compose,
    meter: &mut WorkMeter,
) -> Result<(), KittyMessage> {
    let Some((iw, ih, count)) = store.dims(id) else {
        return Err(KittyMessage::NoEnt(NoEntWhat::Image));
    };
    let src =
        frame_index(c.source_frame, count).ok_or(KittyMessage::NoEnt(NoEntWhat::SourceFrame))?;
    let dst =
        frame_index(c.dest_frame, count).ok_or(KittyMessage::NoEnt(NoEntWhat::DestinationFrame))?;
    let limit = store.limits.compose_pixels();
    let plan = plan_compose(c, iw, ih, src == dst, limit)?;
    let mode = if c.composition == Composition::Overwrite {
        Mode::Overwrite
    } else {
        Mode::Blend
    };
    let px = u64::from(plan.size.0).saturating_mul(u64::from(plan.size.1));
    let unit = if mode == Mode::Blend {
        cost::BLEND_PIXEL
    } else {
        cost::COPY_PIXEL
    };
    let plane = u64::from(iw).saturating_mul(u64::from(ih));
    let shared = !store.frame_unique(id, dst);
    if shared && plane > limit {
        return Err(KittyMessage::Inval(InvalWhat::RectTooLarge));
    }
    let lap = if shared {
        plane.saturating_mul(cost::COPY_PIXEL)
    } else {
        0
    };
    if !meter.spend(px.saturating_mul(unit).saturating_add(lap)) {
        return Err(KittyMessage::Busy);
    }
    let lease = if shared {
        Some(charge_with(
            store,
            scr,
            inactive,
            id,
            pixel_charge(iw, ih),
            ChargeKind::FrameCopy,
        )?)
    } else {
        None
    };
    draw(store, id, (src, dst), &plan, mode, lease, (iw, ih))
}

/// The write of a validated, paid-for compose. Nothing before the last step can fail
/// without leaving the store as it was.
fn draw(
    store: &mut ImageStore,
    id: ImageId,
    (src, dst): (usize, usize),
    plan: &ComposePlan,
    mode: Mode,
    lease: Option<Lease>,
    (iw, ih): (u32, u32),
) -> Result<(), KittyMessage> {
    // A shared handle on the source would make a same-frame destination look shared.
    let source = if src == dst {
        None
    } else {
        store.frame_arc(id, src)
    };
    let row = usize::try_from(plan.size.0)
        .unwrap_or(usize::MAX)
        .saturating_mul(4);
    match lease {
        Some(lease) => {
            let len = usize::try_from(
                u64::from(iw)
                    .saturating_mul(u64::from(ih))
                    .saturating_mul(4),
            )
            .map_err(|_| KittyMessage::NoMem)?;
            let mut buf = Vec::new();
            buf.try_reserve_exact(len)
                .map_err(|_| KittyMessage::NoMem)?;
            let Some(current) = store.frame_arc(id, dst) else {
                return Err(KittyMessage::NoEnt(NoEntWhat::DestinationFrame));
            };
            buf.extend_from_slice(&current.bytes);
            drop(current);
            match &source {
                None => {
                    let mut scratch = Vec::new();
                    blit_within(
                        &mut buf,
                        iw,
                        plan.dest,
                        plan.source,
                        plan.size,
                        mode,
                        &mut scratch,
                    )
                    .map_err(|_| KittyMessage::NoMem)?;
                }
                Some(s) => {
                    let _ = blit(
                        &mut buf,
                        iw,
                        plan.dest,
                        &s.bytes,
                        iw,
                        plan.source,
                        plan.size,
                        mode,
                    );
                }
            }
            let held = lease.bytes();
            let pixels =
                PixelBuf::new(buf.into_boxed_slice(), lease).map_err(|_| KittyMessage::NoMem)?;
            let stats = &mut store.anims.stats;
            stats.frame_copies = stats.frame_copies.saturating_add(1);
            stats.frame_copy_bytes = stats.frame_copy_bytes.saturating_add(held);
            store.replace_frame(id, dst, Arc::new(pixels));
        }
        None => match &source {
            None => {
                let mut scratch = Vec::new();
                scratch
                    .try_reserve_exact(row)
                    .map_err(|_| KittyMessage::NoMem)?;
                store.edit_frame_in_place(id, dst, |px| {
                    let _ = blit_within(
                        px,
                        iw,
                        plan.dest,
                        plan.source,
                        plan.size,
                        mode,
                        &mut scratch,
                    );
                });
            }
            Some(s) => {
                store.edit_frame_in_place(id, dst, |px| {
                    let _ = blit(
                        px,
                        iw,
                        plan.dest,
                        &s.bytes,
                        iw,
                        plan.source,
                        plan.size,
                        mode,
                    );
                });
            }
        },
    }
    Ok(())
}

/// `d=f` / `d=F`. False when the work meter refused (the caller answers `Busy`).
pub(crate) fn delete_frames(
    store: &mut ImageStore,
    del: &Delete,
    meter: &mut WorkMeter,
    scr: &mut dyn ScreenPort,
) -> bool {
    let DeleteTarget::Frames {
        image_id,
        image_number,
        frame,
    } = del.target
    else {
        return true;
    };
    let Ok(id) = resolve(store, image_id, image_number) else {
        return true;
    };
    let count = store.dims(id).map_or(0, |d| d.2);
    let work = cost::NODE.saturating_mul(u64::try_from(count).unwrap_or(u64::MAX));
    if !meter.spend(work) {
        return false;
    }
    if count < 2 {
        if del.free {
            store.remove_image(id, sink(scr));
        }
        return true;
    }
    let n = usize::try_from(frame)
        .unwrap_or(usize::MAX)
        .clamp(1, count)
        .saturating_sub(1);
    let (freed, shown) = {
        let Some(a) = store.image_mut(id).and_then(|im| im.anim.as_mut()) else {
            return true;
        };
        let current = a.current();
        if n >= a.frames.len() {
            return true;
        }
        let gone = a.frames.remove(n);
        let freed = gone.buf.lease_bytes();
        let shown = if n < current {
            a.shift_current_down(); // same pixels stay shown, no repaint
            false
        } else if n == current {
            a.set_current(current); // clamps to the last frame, restarts the timer
            true
        } else {
            false
        };
        a.reindex();
        (freed, shown)
    };
    store.adjust_bytes(0, freed);
    if shown {
        store.refresh_shown(id);
        store.touch();
    }
    true
}
