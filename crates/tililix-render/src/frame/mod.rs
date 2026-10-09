//! Per-pane frame building behind `FrameRenderer`: colours, per-row state and the draw order
//! over a `Snapshot`.

pub use crate::types::{FrameParams, FrameStats, RenderError, RenderedFrame};

mod colors;
mod overlay;
mod rows;

use std::marker::PhantomData;

use tililix_vt::snapshot::Snapshot;

use crate::font::registry::GridHandle;
use crate::font::system::FontSystem;
use crate::gl::instances::ImageInstance;
use crate::gl::targets::PresentTexture;
use crate::gl::Gl;
use crate::types::{FenceHandle, GlError, PaneMemory, TargetId, UnfocusedEffects};

/// One pane's GL objects and per-row CPU state behind a swappable seam. Owner thread; the
/// context is current for every call.
pub trait FrameRenderer {
    /// Rebuilds rows in `rows_changed_since(seen)`, rows the cursor entered or left, and all
    /// rows on an epoch, metrics, default-colour, background, feature, ligature or size
    /// change or after `hide`/`context_lost`. Restarts once if the atlas resets mid-frame.
    fn render(
        &mut self,
        gl: &Gl,
        fonts: &mut FontSystem,
        grid: &GridHandle,
        snapshot: &Snapshot,
        params: &FrameParams,
    ) -> Result<RenderedFrame, RenderError>;
    /// GDK released `target`: back to the pool (deleted if its size is stale); `fence` deleted.
    fn reclaim(&mut self, gl: &Gl, target: TargetId, fence: FenceHandle);
    /// Hidden: frees the scene target, pool textures not lent to GDK except `keep`, row
    /// state, instance buffers and Kitty textures. The shared atlas is untouched.
    fn hide(&mut self, gl: &Gl, keep: Option<TargetId>);
    /// The context is gone: forget every GL handle without a GL call; the next render recreates.
    fn context_lost(&mut self);
    /// Pane disposed: deletes everything except the presentation textures still lent to
    /// GDK, which it returns; the caller deletes each when GDK releases it.
    fn destroy(&mut self, gl: &Gl) -> Vec<PresentTexture>;
    /// What the pane holds now.
    fn memory(&self) -> PaneMemory;
}

/// The GL frame renderer of one pane. Owner thread only.
pub struct Renderer {
    _not_send: PhantomData<*const ()>,
}

impl Renderer {
    /// Holds no GL object until the first `render`. Not implemented yet: returns an empty renderer.
    pub fn new() -> Self {
        Self {
            _not_send: PhantomData,
        }
    }
}

impl Default for Renderer {
    fn default() -> Self {
        Self::new()
    }
}

/// Not implemented yet: `render` returns `GlError::Other`, `reclaim` drops the fence handle by value,
/// `hide` and `context_lost` do nothing, `destroy` returns no texture, `memory` is zero.
impl FrameRenderer for Renderer {
    fn render(
        &mut self,
        _gl: &Gl,
        _fonts: &mut FontSystem,
        _grid: &GridHandle,
        _snapshot: &Snapshot,
        _params: &FrameParams,
    ) -> Result<RenderedFrame, RenderError> {
        Err(RenderError::Gl(GlError::Other(
            "not implemented yet".into(),
        )))
    }

    fn reclaim(&mut self, _gl: &Gl, _target: TargetId, _fence: FenceHandle) {}

    fn hide(&mut self, _gl: &Gl, _keep: Option<TargetId>) {}

    fn context_lost(&mut self) {}

    fn destroy(&mut self, _gl: &Gl) -> Vec<PresentTexture> {
        Vec::new()
    }

    fn memory(&self) -> PaneMemory {
        PaneMemory::default()
    }
}

/// Opacity below which unfocused text is drawn as blocks instead of glyphs.
const REDACT_THRESHOLD: f32 = 0.2;

/// Copied from the Cairo renderer. Desaturates toward WCAG luminance gray, then lowers alpha;
/// returns (rgb, alpha, redacted) where redacted = opacity < 0.2 (draw a block, not text).
/// Channels are straight sRGB in 0..=1.
pub fn apply_unfocused_effects(
    rgb: [f32; 3],
    alpha: f32,
    fx: UnfocusedEffects,
) -> ([f32; 3], f32, bool) {
    let [mut r, mut g, mut b] = rgb;
    let mut a = alpha;
    if fx.desaturation > 0.0 {
        let gray = 0.2126 * r + 0.7152 * g + 0.0722 * b;
        r += (gray - r) * fx.desaturation;
        g += (gray - g) * fx.desaturation;
        b += (gray - b) * fx.desaturation;
    }
    if fx.transparency > 0.0 {
        let opacity = 1.0 - fx.transparency;
        if opacity < REDACT_THRESHOLD {
            return ([r, g, b], REDACT_THRESHOLD, true);
        }
        a *= opacity;
    }
    ([r, g, b], a, false)
}

/// Copied from the Cairo renderer, in device px (libghostty's placement pixels are device
/// px): destination relative to the grid origin, source in texels. None when a cell size or
/// a destination/source extent is zero, as libghostty and Ghostty skip those.
pub fn placement_geometry(
    info: &tililix_vt::PlacementRenderInfo,
    cell_px: (u32, u32),
) -> Option<ImageInstance> {
    let extents = [
        cell_px.0,
        cell_px.1,
        info.pixel_width,
        info.pixel_height,
        info.source_width,
        info.source_height,
    ];
    if extents.contains(&0) {
        return None;
    }
    let (cw, ch) = (f64::from(cell_px.0), f64::from(cell_px.1));
    let dest_x = f64::from(info.viewport_col) * cw + f64::from(info.x_offset);
    let dest_y = f64::from(info.viewport_row) * ch + f64::from(info.y_offset);
    Some(ImageInstance {
        dest: [
            dest_x as f32,
            dest_y as f32,
            info.pixel_width as f32,
            info.pixel_height as f32,
        ],
        src: [
            info.source_x as f32,
            info.source_y as f32,
            info.source_width as f32,
            info.source_height as f32,
        ],
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::UnfocusedEffects;

    const NONE: UnfocusedEffects = UnfocusedEffects {
        transparency: 0.0,
        desaturation: 0.0,
    };

    #[test]
    fn zero_effects_change_nothing() {
        assert_eq!(
            apply_unfocused_effects([0.2, 0.4, 0.6], 0.5, NONE),
            ([0.2, 0.4, 0.6], 0.5, false)
        );
    }

    #[test]
    fn full_desaturation_gives_luminance_gray() {
        let fx = UnfocusedEffects {
            transparency: 0.0,
            desaturation: 1.0,
        };
        let ([r, g, b], a, redacted) = apply_unfocused_effects([1.0, 0.0, 0.0], 1.0, fx);
        for c in [r, g, b] {
            assert!((c - 0.2126).abs() < 1e-6, "{c}");
        }
        assert_eq!((a, redacted), (1.0, false));
    }

    #[test]
    fn transparency_scales_alpha() {
        let fx = UnfocusedEffects {
            transparency: 0.25,
            desaturation: 0.0,
        };
        let (_, a, redacted) = apply_unfocused_effects([0.5; 3], 0.5, fx);
        assert!((a - 0.375).abs() < 1e-6, "{a}");
        assert!(!redacted);
    }

    #[test]
    fn opacity_below_threshold_redacts_at_a_fixed_alpha() {
        let fx = UnfocusedEffects {
            transparency: 0.85,
            desaturation: 0.0,
        };
        assert_eq!(apply_unfocused_effects([0.5; 3], 0.5, fx).1, 0.2);
        assert!(apply_unfocused_effects([0.5; 3], 0.5, fx).2);
    }

    use tililix_vt::PlacementRenderInfo;

    /// A 4x2-pixel image placed at cell (1, 2), drawn at 8x4 px.
    fn info() -> PlacementRenderInfo {
        PlacementRenderInfo {
            image_id: 1,
            viewport_col: 2,
            viewport_row: 1,
            visible: true,
            pixel_width: 8,
            pixel_height: 4,
            grid_cols: 1,
            grid_rows: 1,
            source_x: 0,
            source_y: 0,
            source_width: 4,
            source_height: 2,
            x_offset: 0,
            y_offset: 0,
        }
    }

    #[test]
    fn geometry_scales_source_to_placement_pixel_size() {
        let g = placement_geometry(&info(), (10, 20)).expect("drawable placement");
        assert_eq!(g.dest, [20.0, 20.0, 8.0, 4.0]);
        assert_eq!(g.src, [0.0, 0.0, 4.0, 2.0]);
    }

    #[test]
    fn geometry_ignores_grid_size() {
        let i = PlacementRenderInfo {
            grid_cols: 0,
            grid_rows: 0,
            ..info()
        };
        assert!(placement_geometry(&i, (10, 20)).is_some());
    }

    #[test]
    fn geometry_rejects_zero_destination() {
        for (w, h) in [(0, 4), (8, 0), (0, 0)] {
            let i = PlacementRenderInfo {
                pixel_width: w,
                pixel_height: h,
                ..info()
            };
            assert_eq!(placement_geometry(&i, (10, 20)), None, "dest {w}x{h}");
        }
    }

    #[test]
    fn geometry_rejects_zero_source() {
        for (w, h) in [(0, 2), (4, 0)] {
            let i = PlacementRenderInfo {
                source_width: w,
                source_height: h,
                ..info()
            };
            assert_eq!(placement_geometry(&i, (10, 20)), None, "source {w}x{h}");
        }
    }

    #[test]
    fn geometry_rejects_zero_cell_size() {
        assert_eq!(placement_geometry(&info(), (0, 20)), None);
        assert_eq!(placement_geometry(&info(), (10, 0)), None);
    }

    #[test]
    fn geometry_keeps_offsets_and_partly_visible_cells() {
        let i = PlacementRenderInfo {
            viewport_col: -1,
            x_offset: 3,
            y_offset: 2,
            source_x: 1,
            ..info()
        };
        let g = placement_geometry(&i, (10, 20)).expect("drawable placement");
        assert_eq!((g.dest[0], g.dest[1]), (-7.0, 22.0));
        assert_eq!(g.src[0], 1.0);
    }
}
