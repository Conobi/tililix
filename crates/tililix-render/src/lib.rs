//! GL terminal renderer: Pango shapes and rasterises glyphs into shared atlases and the GPU
//! composes each pane into one texture. GTK-free; every `unsafe` block lives in `ffi.rs`,
//! the only module exempt from the crate's `deny(unsafe_code)`.

#![deny(unsafe_code)]

pub mod clock;
pub mod compat;
pub mod font;
pub mod frame;
pub mod gl;
pub mod preview;
pub mod shader;
pub mod text;
pub mod types;

#[allow(unsafe_code)]
mod ffi;

#[cfg(feature = "test-egl")]
pub mod testing;
