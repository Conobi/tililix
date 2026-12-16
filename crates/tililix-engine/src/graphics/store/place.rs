//! Creating a placement: validation against the final graph, the cap, the charge and the anchor.

use std::collections::BTreeSet;

use crate::graphics::budget::{cost, ChargeKind, Charger, Evictor, Lease, WorkMeter};
use crate::graphics::command::{CursorMove, Display};
use crate::graphics::display::cursor::{cursor_plan, plan_cost, CursorPlan};
use crate::graphics::kernels::CHARGE_FLOOR;
use crate::graphics::placement::{
    Anchored, ChainFault, Geometry, ImageId, Placement, PlacementKey, PlacementSlot,
};
use crate::graphics::response::{InvalWhat, KittyMessage, NoEntWhat, NoSpaceWhat, ParentWhat};
use crate::graphics::store::evict::StoreEvictor;
use crate::graphics::store::hooks;
use crate::graphics::store::images::ImageStore;
use crate::graphics::store::port::{
    sink, Anchor, AnchorError, AnchorPolicy, AnchorState, ScreenPort,
};
use crate::graphics::store::rules::depth_fits;
use crate::storage::Region;
use crate::sync::Arc;

/// What a placement needs besides the store: the screen, the other screen's evictor and the
/// work meter.
pub(crate) struct PlaceCx<'a> {
    pub(crate) scr: &'a mut dyn ScreenPort,
    pub(crate) inactive: Option<&'a mut dyn Evictor>,
    pub(crate) meter: &'a mut WorkMeter,
}

enum Site {
    Virtual,
    Fixed,
    Relative {
        parent: PlacementKey,
        dh: i32,
        dv: i32,
    },
}

impl ImageStore {
    fn cap(&self) -> usize {
        usize::try_from(self.limits.placements()).unwrap_or(usize::MAX)
    }

    /// Creates (or replaces) the placement `d` describes on `image`. `Ok(None)` means the
    /// position was already pruned: nothing is made and the reply is still `OK`.
    pub(crate) fn place(
        &mut self,
        image: ImageId,
        d: &Display,
        cx: &mut PlaceCx<'_>,
    ) -> Result<Option<PlacementKey>, KittyMessage> {
        let slot = if d.placement_id != 0 {
            PlacementSlot::External(d.placement_id)
        } else {
            self.index
                .fresh_internal(image)
                .ok_or(KittyMessage::NoSpace(NoSpaceWhat::Placements))?
        };
        let key = PlacementKey { image, slot };
        if !cx.meter.spend(cost::NODE.saturating_mul(2)) {
            return Err(KittyMessage::Busy);
        }
        let (mut site, mut carried) = self.plan_site(key, d, cx)?;
        if self.index.get(key).is_none() && self.index.len() >= self.cap() {
            // Removing the chain the new placement hangs from would leave it without a parent.
            let spare = match site {
                Site::Relative { parent, .. } => Some(self.index.root_of(parent)),
                _ => None,
            };
            self.make_room(cx, spare)?;
        }
        self.pins = [
            Some(image),
            match site {
                Site::Relative { parent, .. } => Some(parent.image),
                _ => None,
            },
        ];
        let charged = self.charge_placement(cx);
        self.pins = [None, None];
        let (lease, evicted) = charged?;
        if evicted > 0 {
            (site, carried) = self.plan_site(key, d, cx)?;
        }
        let created = self.tick();
        let old_fixed = matches!(
            self.index.get(key).map(|p| p.anchored),
            Some(Anchored::Fixed { .. })
        );
        let replacing = self.index.get(key).is_some();
        let mut removed_old = false;
        let anchored = match site {
            Site::Virtual => Anchored::Virtual,
            Site::Relative { parent, dh, dv } => Anchored::Relative { parent, dh, dv },
            Site::Fixed => {
                let pos = cx.scr.cursor_pos();
                let anchor = match cx.scr.track(pos, AnchorPolicy::DropOnChange) {
                    Ok(anchor) => anchor,
                    Err(AnchorError::AlreadyPruned) => return Ok(None),
                    Err(AnchorError::Full) => {
                        // Replacing a fixed placement frees its anchor first, once.
                        if !(replacing && old_fixed) {
                            return Err(KittyMessage::NoSpace(NoSpaceWhat::Placements));
                        }
                        self.remove_placement(key, sink(&mut *cx.scr));
                        removed_old = true;
                        match cx.scr.track(pos, AnchorPolicy::DropOnChange) {
                            Ok(anchor) => anchor,
                            Err(_) => {
                                // The old placement is gone: so are the children hanging from it.
                                self.remove_subtree(key, sink(&mut *cx.scr));
                                return Err(KittyMessage::NoSpace(NoSpaceWhat::Placements));
                            }
                        }
                    }
                };
                Anchored::Fixed { anchor }
            }
        };
        if replacing && !removed_old {
            self.remove_placement(key, sink(&mut *cx.scr));
        }
        let geometry = Geometry::from_display(d, cx.scr.cell_px());
        self.insert_placement(Placement::new(
            key, anchored, geometry, created, carried, lease,
        ));
        if let Anchored::Relative { parent, .. } = anchored {
            self.index.bump_heights(parent, carried);
        }
        Ok(Some(key))
    }

    /// Where the placement goes and the height bound it carries, from the graph as it is now.
    fn plan_site(
        &mut self,
        key: PlacementKey,
        d: &Display,
        cx: &mut PlaceCx<'_>,
    ) -> Result<(Site, u8), KittyMessage> {
        let carried = self.index.get(key).map_or(0, Placement::height);
        if d.virtual_placement {
            // Also checked by `display` before the image lookup; `a=T` reaches only this one.
            if d.parent_id != 0 {
                return Err(KittyMessage::Inval(InvalWhat::VirtualParent));
            }
            return Ok((Site::Virtual, carried));
        }
        if d.parent_id == 0 {
            return Ok((Site::Fixed, carried));
        }
        let parent_image = ImageId::new(d.parent_id)
            .filter(|id| self.contains(*id))
            .ok_or(KittyMessage::NoParent(ParentWhat::Image))?;
        let parent = if d.parent_placement != 0 {
            PlacementKey {
                image: parent_image,
                slot: PlacementSlot::External(d.parent_placement),
            }
        } else {
            self.index
                .first_of(parent_image)
                .ok_or(KittyMessage::NoParent(ParentWhat::Placement))?
        };
        self.reap_if_dropped(parent, &mut *cx.scr);
        if self.index.get(parent).is_none() {
            return Err(KittyMessage::NoParent(ParentWhat::Placement));
        }
        if parent == key {
            return Err(KittyMessage::Inval(InvalWhat::SelfParent));
        }
        let up = match self.index.up_chain(parent, key) {
            Ok(up) => up,
            Err(ChainFault::Cycle) => return Err(KittyMessage::Cycle),
            Err(ChainFault::TooDeep) => return Err(KittyMessage::TooDeep),
            Err(ChainFault::Missing) => return Err(KittyMessage::NoEnt(NoEntWhat::ParentAncestor)),
        };
        let max = self.limits.parent_chain();
        let mut height = carried;
        if !depth_fits(up, height, max) {
            if height > 0 && self.index.has_children(key) {
                height = self
                    .index
                    .exact_height(key, &mut *cx.meter)
                    .ok_or(KittyMessage::Busy)?;
                self.index.set_height(key, height);
            }
            if !depth_fits(up, height, max) {
                return Err(KittyMessage::TooDeep);
            }
        }
        Ok((
            Site::Relative {
                parent,
                dh: d.h_offset,
                dv: d.v_offset,
            },
            height,
        ))
    }

    /// Removes a placement whose anchor storage already dropped (its event is not delivered yet).
    fn reap_if_dropped(&mut self, key: PlacementKey, scr: &mut dyn ScreenPort) {
        let anchor = match self.index.get(key).map(|p| p.anchored) {
            Some(Anchored::Fixed { anchor }) => anchor,
            _ => return,
        };
        if matches!(scr.anchor_pos(anchor), AnchorState::Dropped(_)) {
            self.remove_subtree(key, sink(scr));
        }
    }

    /// At the placement cap: removes the oldest fixed placement that is not on the live screen
    /// (and is not `spare`, the root of the new placement's chain).
    fn make_room(
        &mut self,
        cx: &mut PlaceCx<'_>,
        spare: Option<PlacementKey>,
    ) -> Result<(), KittyMessage> {
        // Paid before the screen is asked: the live anchors are among the ones the store tracks.
        let nodes = u64::try_from(self.index.anchors_len()).unwrap_or(u64::MAX);
        if !cx.meter.spend(cost::NODE.saturating_mul(nodes)) {
            return Err(KittyMessage::Busy);
        }
        let rows = cx.scr.size().rows;
        let live: BTreeSet<Anchor> = cx
            .scr
            .anchors_in_rows(0..rows)
            .into_iter()
            .map(|(anchor, _)| anchor)
            .collect();
        let Some(victim) = self.index.oldest_off_screen(&live, spare) else {
            return Err(KittyMessage::NoSpace(NoSpaceWhat::Placements));
        };
        self.remove_subtree(victim, sink(&mut *cx.scr));
        Ok(())
    }

    /// The 256-byte lease of a placement, evicting this pane's other images when it must, and
    /// how many images that took.
    fn charge_placement(&mut self, cx: &mut PlaceCx<'_>) -> Result<(Lease, u64), KittyMessage> {
        let (pool, pane, screen) = (Arc::clone(&self.pool), Arc::clone(&self.pane), self.screen);
        let mut active = StoreEvictor {
            store: self,
            anchors: sink(&mut *cx.scr),
        };
        let inactive = cx.inactive.as_deref_mut().map(|e| e as &mut dyn Evictor);
        let mut charger = Charger::new(&pool, &pane, screen, &mut active, inactive);
        let lease = charger
            .charge(CHARGE_FLOOR, ChargeKind::Placement)
            .map_err(|_| KittyMessage::NoSpace(NoSpaceWhat::Memory))?;
        Ok((lease, charger.evictions()))
    }

    /// The cursor plan of placing `image` with `d`, when the placement moves the cursor: not
    /// with `C=1`, not virtual, not relative, and only when its extent is known.
    pub(crate) fn cursor_plan_for(
        &self,
        image: ImageId,
        d: &Display,
        scr: &dyn ScreenPort,
    ) -> Option<CursorPlan> {
        if d.cursor_move != CursorMove::After || d.virtual_placement || d.parent_id != 0 {
            return None;
        }
        let data = self.image(image)?.data();
        let cell = scr.cell_px();
        let grid = Geometry::from_display(d, cell).extent(data.width, data.height, cell)?;
        Some(cursor_plan(
            scr.size(),
            cell,
            scr.region(),
            scr.cursor(),
            grid,
        ))
    }

    /// `place` as a reply: `OK` for a made or pruned placement, the refusal otherwise. The
    /// cursor loop is paid before anything is placed: a short meter answers `Busy` with the
    /// store untouched, and credit paid for a refused command is not refunded.
    pub(crate) fn place_message(
        &mut self,
        image: ImageId,
        d: &Display,
        cx: &mut PlaceCx<'_>,
    ) -> KittyMessage {
        let plan = self.cursor_plan_for(image, d, &*cx.scr);
        if let Some(p) = &plan {
            let partial = cx.scr.region() != Region::full(cx.scr.size());
            let nodes = u64::try_from(self.index.anchors_len()).unwrap_or(u64::MAX);
            if !cx.meter.spend(plan_cost(p, partial, nodes)) {
                return KittyMessage::Busy;
            }
        }
        match self.place(image, d, cx) {
            Ok(Some(key)) => {
                hooks::after_place(self, key, d, &mut *cx.scr, cx.meter, plan);
                KittyMessage::Ok
            }
            Ok(None) => KittyMessage::Ok,
            Err(message) => message,
        }
    }
}
