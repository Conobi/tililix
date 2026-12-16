//! Key, mouse, paste and focus encoders and the Kitty keyboard flag stack.

pub mod focus;
pub(crate) mod kitty_keys;
pub mod kitty_stack;
pub mod legacy;
pub mod mods;
pub mod mouse;
pub mod paste;
pub mod text;

pub use kitty_stack::{KittyFlags, KittySetMode, KittyStack};
pub use legacy::*;
pub use mods::Mods;
pub use mouse::{
    alternate_scroll, encode_mouse, AltScrollBytes, AltScrollModes, MouseButton, MouseBytes,
    MouseEvent, MouseFormat, MouseGeometry, MouseKind, MouseModes, MouseState, MouseTracking,
};
pub use text::{classify_typed_text, ControlInText, KeyText, TypedText};
