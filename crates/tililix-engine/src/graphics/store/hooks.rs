//! Seams for display and animation, which are not written yet. Each function is called from
//! one place; the code that owns it fills the body and keeps the signature.

use crate::graphics::command::{Delete, Display};
use crate::graphics::placement::PlacementKey;
use crate::graphics::response::{InvalWhat, KittyMessage};
use crate::graphics::store::images::ImageStore;
use crate::graphics::store::port::ScreenPort;
use crate::graphics::transfer::Transmitted;

/// After a placement was made (any kind; the hook decides what is visible): the cursor moves
/// past it (display code to come: margins, `C=1`; virtual and relative placements move nothing).
pub(crate) fn after_place(
    _store: &mut ImageStore,
    _key: PlacementKey,
    _display: &Display,
    _scr: &mut dyn ScreenPort,
) {
}

/// An `a=f` transmission (`t.purpose` is `Purpose::Frame`) reached the store: applies it and
/// answers. Refused until animation fills it; the finished pixels are dropped here.
pub(crate) fn store_frame(
    _store: &mut ImageStore,
    _scr: &mut dyn ScreenPort,
    _t: Transmitted,
) -> KittyMessage {
    KittyMessage::Inval(InvalWhat::InvalidData)
}

/// `d=f` / `d=F`: delete animation frames (animation code to come).
pub(crate) fn delete_frames(_store: &mut ImageStore, _del: &Delete) {}
