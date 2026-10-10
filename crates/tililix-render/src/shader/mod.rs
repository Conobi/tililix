//! Ghostty custom shaders. GL-free: validating untrusted shader text (`source`), picking the
//! GLSL dialect and assembling Ghostty's prefix for it (`dialect`), and the std140 uniform
//! block with the per-pane state that fills it (`uniforms`). On the GL context: the programs
//! shared by every pane (`library`) and one pane's pass chain (`chain`).

pub mod dialect;
pub mod header;
pub mod source;
pub mod uniforms;

pub(crate) mod chain;
pub mod library;
