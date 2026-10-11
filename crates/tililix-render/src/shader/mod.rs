//! Custom shaders. GL-free: validating untrusted shader text and reading a Tililix shader's
//! layout (`source`), the GLSL dialect and Ghostty's prefix (`dialect`), Tililix program text
//! (`tililix`), the std140 blocks and the per-pane state that fills them (`uniforms` for
//! Ghostty's `Globals`, `inputs` for the Tililix blocks), a file's description (`header`). On
//! the GL context: the programs shared by every pane (`library`), one pane's shader stack
//! (`stack`) and a Tililix shader's buffers in one pane (`buffers`).

pub mod dialect;
pub mod header;
pub mod inputs;
pub mod source;
pub mod tililix;
pub mod uniforms;

pub(crate) mod buffers;
pub mod library;
pub mod stack;
