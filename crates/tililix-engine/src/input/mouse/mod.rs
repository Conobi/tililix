//! Mouse reports and alternate scroll: pure functions from a pointer event, the terminal's
//! mouse modes and the surface geometry to at most 32 bytes.

mod alt_scroll;
mod encode;
mod geometry;
mod state;
mod types;

pub use alt_scroll::{alternate_scroll, AltScrollBytes, AltScrollModes, MAX_ALT_SCROLL_KEYS};
pub use encode::encode_mouse;
pub use geometry::{axis_to_cell, axis_to_pixel, MouseGeometry};
pub use state::MouseState;
pub use types::{
    GridCell, MouseButton, MouseBytes, MouseEvent, MouseFormat, MouseKind, MouseModes,
    MouseTracking, MOUSE_OUT_MAX,
};

#[cfg(kani)]
#[path = "../../../kani/input_mouse.rs"]
mod proofs;
