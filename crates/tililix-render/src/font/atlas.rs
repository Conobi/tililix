//! CPU glyph atlases: shelf packing, growth in place (no rect moves), reset at the cap with
//! a new epoch, and the dirty-rect log the GL side uploads.

/// Side of a new atlas, both formats, px.
pub const ATLAS_START_SIDE: u32 = 512;
/// Largest R8 atlas side; also capped by `FontSystem::set_max_texture_size`.
pub const R8_CAP: u32 = 4096;
/// Largest RGBA atlas side; also capped by `FontSystem::set_max_texture_size`.
pub const RGBA_CAP: u32 = 2048;
