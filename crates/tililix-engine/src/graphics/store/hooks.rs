//! Seams for display and animation, which are not written yet. Each function is called from
//! one place; the code that owns it fills the body and keeps the signature.

use crate::graphics::budget::WorkMeter;
use crate::graphics::command::{Delete, Display};
use crate::graphics::display::cursor::{run_plan, CursorPlan};
use crate::graphics::placement::PlacementKey;
use crate::graphics::response::KittyMessage;
use crate::graphics::store::images::ImageStore;
use crate::graphics::store::port::ScreenPort;
use crate::graphics::transfer::Transmitted;

/// After a placement was made (any kind): runs the cursor loop of a visible fixed placement.
/// The plan was made and paid before the placement; virtual and relative placements and
/// `C=1` carry none.
pub(crate) fn after_place(
    store: &mut ImageStore,
    _key: PlacementKey,
    _display: &Display,
    scr: &mut dyn ScreenPort,
    meter: &mut WorkMeter,
    plan: Option<CursorPlan>,
) {
    if let Some(plan) = plan {
        run_plan(store, scr, meter, plan);
    }
}

/// An `a=f` transmission (`t.purpose` is `Purpose::Frame`) reached the store: applies it and
/// answers.
pub(crate) fn store_frame(
    store: &mut ImageStore,
    scr: &mut dyn ScreenPort,
    t: Transmitted,
    meter: &mut WorkMeter,
) -> KittyMessage {
    crate::graphics::animation::frames::store_frame(store, scr, t, meter)
}

/// `d=f` / `d=F`: delete animation frames. False when the work meter refused (the caller
/// answers `Busy`).
pub(crate) fn delete_frames(
    store: &mut ImageStore,
    del: &Delete,
    meter: &mut WorkMeter,
    scr: &mut dyn ScreenPort,
) -> bool {
    crate::graphics::animation::control::delete_frames(store, del, meter, scr)
}
