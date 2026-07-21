//! Drag-and-drop infrastructure for pane rearrangement.
//!
//! Provides drop zone overlay drawing for the SessionWidget's pane wrappers.

use tililix_core::DragQuadrant;
use std::cell::Cell;
use std::rc::Rc;

/// Shared state for a pane's drop zone overlay.
///
/// Tracks the current quadrant during drag-over so the DrawingArea
/// can render the appropriate highlight region.
pub(crate) struct DropZoneState {
    /// Whether a drag is currently hovering over this pane.
    pub active: Cell<bool>,
    /// Which quadrant the cursor is in.
    pub quadrant: Cell<DragQuadrant>,
}

impl Default for DropZoneState {
    fn default() -> Self {
        Self {
            active: Cell::new(false),
            quadrant: Cell::new(DragQuadrant::Right),
        }
    }
}

/// Creates a DrawingArea overlay that renders the drop zone highlight.
///
/// Returns the DrawingArea and the shared state that controls its appearance.
/// The DrawingArea should be added as an overlay child of the pane wrapper.
pub(crate) fn create_drop_zone_overlay() -> (gtk4::DrawingArea, Rc<DropZoneState>) {
    use gtk4::prelude::*;

    let state = Rc::new(DropZoneState::default());
    let drawing = gtk4::DrawingArea::new();
    drawing.set_halign(gtk4::Align::Fill);
    drawing.set_valign(gtk4::Align::Fill);
    drawing.set_hexpand(true);
    drawing.set_vexpand(true);
    drawing.set_can_target(false);
    drawing.set_visible(false);

    let state_ref = state.clone();
    drawing.set_draw_func(move |_area, cr, width, height| {
        if !state_ref.active.get() {
            return;
        }

        let q = state_ref.quadrant.get();
        let w = width as f64;
        let h = height as f64;

        let (x, y, rw, rh) = match q {
            DragQuadrant::Left => (0.0, 0.0, w / 2.0, h),
            DragQuadrant::Right => (w / 2.0, 0.0, w / 2.0, h),
            DragQuadrant::Top => (0.0, 0.0, w, h / 2.0),
            DragQuadrant::Bottom => (0.0, h / 2.0, w, h / 2.0),
        };

        // Accent color at 30% opacity.
        cr.set_source_rgba(0.21, 0.52, 0.89, 0.3);
        cr.rectangle(x, y, rw, rh);
        let _ = cr.fill();
    });

    (drawing, state)
}
