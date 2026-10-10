//! GL terminal renderer: Pango shapes and rasterises glyphs into shared atlases and the GPU
//! composes each pane into one texture. GTK-free; every `unsafe` block lives in `ffi.rs`.

pub mod clock;
pub mod font;
pub mod frame;
pub mod gl;
pub mod shader;
pub mod text;
pub mod types;

mod ffi;

#[cfg(feature = "test-egl")]
pub mod testing;
