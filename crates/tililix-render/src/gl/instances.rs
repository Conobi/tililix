//! Instance layouts as the shaders read them: `#[repr(C)]`, device px relative to the grid
//! origin, colours straight sRGB RGBA8. Change only together with the vertex attribute setup.

use super::buffers::Instance;

/// Cell background run. Default-background cells emit none (the clear covers them).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct BgInstance {
    pub col: u16,
    pub row: u16,
    pub span: u16,
    pub _pad: u16,
    pub color: [u8; 4],
}

/// Atlas glyph or solid quad, device px relative to the grid origin (28 bytes).
/// `bg`: straight sRGB + alpha of what lies under the glyph's anchor cell (explicit cell
/// background, selection-blended where the selection covers it, else the pane background);
/// the luminance correction blends against it. Ignored for SOLID and COLOR_ATLAS.
/// `cell`: (col, row) whose letter shift moves the quad, the first cell of its glyph cluster;
/// unused without letter moves and for `STATIC` quads.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct GlyphInstance {
    pub x: i16,
    pub y: i16,
    pub w: u16,
    pub h: u16,
    pub atlas_x: u16,
    pub atlas_y: u16,
    pub color: [u8; 4],
    pub bg: [u8; 4],
    pub flags: u8,
    pub _pad: [u8; 3],
    pub cell: [u16; 2],
}

/// Bits of `GlyphInstance::flags`; neither set = R8 atlas with luminance correction.
pub mod glyph_flags {
    /// Sample the RGBA atlas (colour glyph); no luminance correction.
    pub const COLOR_ATLAS: u8 = 1;
    /// No atlas sample: decoration, selection, URL underline, cursor quad.
    pub const SOLID: u8 = 2;
    /// Never moved by letter shifts: the selection highlight stays on its cells.
    pub const STATIC: u8 = 4;
}

/// Kitty placement: destination (x, y, w, h) device px relative to the grid origin; source texels.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct ImageInstance {
    pub dest: [f32; 4],
    pub src: [f32; 4],
}

impl Instance for BgInstance {}
impl Instance for GlyphInstance {}
impl Instance for ImageInstance {}

#[cfg(test)]
mod tests {
    use std::mem::{align_of, offset_of, size_of};

    use super::*;

    #[test]
    fn layouts_match_the_vertex_attributes() {
        assert_eq!((size_of::<BgInstance>(), align_of::<BgInstance>()), (12, 2));
        assert_eq!(offset_of!(BgInstance, color), 8);
        assert_eq!(
            (size_of::<GlyphInstance>(), align_of::<GlyphInstance>()),
            (28, 2)
        );
        assert_eq!(offset_of!(GlyphInstance, atlas_x), 8);
        assert_eq!(offset_of!(GlyphInstance, color), 12);
        assert_eq!(offset_of!(GlyphInstance, bg), 16);
        assert_eq!(offset_of!(GlyphInstance, flags), 20);
        assert_eq!(offset_of!(GlyphInstance, cell), 24);
        assert_eq!(
            (size_of::<ImageInstance>(), align_of::<ImageInstance>()),
            (32, 4)
        );
        assert_eq!(offset_of!(ImageInstance, src), 16);
    }
}
