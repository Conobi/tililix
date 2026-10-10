//! Ghostty custom shaders, the GL-free half: validating untrusted shader text, picking the
//! GLSL dialect and assembling Ghostty's prefix for it, and the std140 uniform block with the
//! per-pane state that fills it. No GL calls, no I/O.

pub mod dialect;
pub mod source;
pub mod uniforms;
