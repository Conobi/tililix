//! GL scene runner of the measurement tests: `Renderer` per pane on surfaceless EGL with the
//! machine's driver (`Driver::Default`, mesa_glthread off) and one shared `FontSystem`.
//! Includers declare `font_common` and `scene_common` at their root.

#![allow(dead_code)]

use tililix_render::font::registry::GridHandle;
use tililix_render::font::system::FontSystem;
use tililix_render::frame::{FrameRenderer, Renderer};
use tililix_render::gl::GlApi;
use tililix_render::testing::{Driver, EglHarness};
use tililix_render::types::{
    CellMetrics, CursorStyle, FeatureSetId, FontRenderOptions, FontSpec, FrameParams, FrameStats,
    GlError, HintStyle, SrgbAlpha, UnfocusedEffects,
};
use tililix_vt::snapshot::Snapshot;

use crate::font_common;
use crate::scene_common::{SceneRenderer, MEASURED_FRAMES, SCENE_FONT, WARMUP_FRAMES};

/// The GL side of the measurement: what one main thread renders for `panes` panes.
pub struct GlRunner {
    harness: EglHarness,
    fonts: FontSystem,
    grid: GridHandle,
    metrics: CellMetrics,
    feature_set: FeatureSetId,
    panes: Vec<Renderer>,
    name: String,
    budget: (usize, usize),
}

impl GlRunner {
    /// Scene font at 96 dpi, scale 1. Fails when the render node offers no usable context.
    pub fn new(api: GlApi) -> Result<Self, GlError> {
        font_common::init();
        let harness = EglHarness::new(api, Driver::Default)?;
        let mut fonts = FontSystem::new();
        fonts.set_max_texture_size(harness.gl().caps().max_texture_size);
        let (family, points) = SCENE_FONT;
        let options = FontRenderOptions {
            hint_style: HintStyle::Slight,
        };
        let grid = fonts
            .acquire(&FontSpec::new(family, points, 96.0, 1.0, options))
            .map_err(|e| GlError::Other(e.to_string()))?;
        let metrics = fonts.metrics(&grid);
        let feature_set = fonts.intern_features(&grid, &[], true);
        Ok(Self {
            harness,
            fonts,
            grid,
            metrics,
            feature_set,
            panes: Vec::new(),
            name: format!("gl-{api:?}"),
            budget: (WARMUP_FRAMES, MEASURED_FRAMES),
        })
    }

    /// llvmpipe / softpipe: CPU figures are printed, not gated.
    pub fn is_software(&self) -> bool {
        self.harness.gl().caps().is_software()
    }

    /// The GL renderer string of the driver in use.
    pub fn driver(&self) -> String {
        self.harness.gl().caps().renderer.clone()
    }

    /// Experiment: also break shaping runs at blank cells.
    pub fn set_break_at_blanks(&mut self, on: bool) {
        self.fonts.set_break_at_blanks(on);
    }

    /// (warm-up, measured) frames per scene, e.g. another runner's budget so both measure
    /// the same frames.
    pub fn set_frame_budget(&mut self, budget: (usize, usize)) {
        self.budget = budget;
    }

    fn params(&self, snap: &Snapshot) -> FrameParams {
        let n = |v: usize| u32::try_from(v).unwrap_or(u32::MAX);
        FrameParams {
            size_px: (
                n(snap.cols()) * self.metrics.width,
                n(snap.rows()) * self.metrics.height,
            ),
            scale: 1.0,
            top_inset_px: 0,
            focused: true,
            cursor_visible: true,
            cursor_style: CursorStyle::Block,
            selection_color: SrgbAlpha {
                rgb: [0x66, 0x99, 0xff],
                alpha: 0.3,
            },
            hovered_url: Vec::new(),
            unfocused: UnfocusedEffects::default(),
            background: SrgbAlpha {
                rgb: [0x1e, 0x1e, 0x2e],
                alpha: 1.0,
            },
            ligatures: true,
            feature_set: self.feature_set,
            preedit: None,
            shader: None,
        }
    }
}

impl SceneRenderer for GlRunner {
    fn name(&self) -> &str {
        &self.name
    }

    /// Keeps the pane renderers when the pane count is unchanged (the font entry and pool
    /// stay warm across scenes); otherwise destroys them. Every texture was already released.
    fn begin_scene(&mut self, panes: usize, _rows: u16, _cols: u16) {
        if self.panes.len() == panes {
            return;
        }
        let gl = self.harness.gl();
        for mut renderer in self.panes.drain(..) {
            renderer.destroy(gl).into_iter().for_each(|t| t.delete(gl));
        }
        self.panes = (0..panes).map(|_| Renderer::new()).collect();
    }

    /// Renders the pane and releases its texture at once, as GDK does a frame later.
    fn frame(&mut self, pane: usize, snap: &Snapshot) -> Option<FrameStats> {
        let params = self.params(snap);
        let gl = self.harness.gl();
        let renderer = &mut self.panes[pane];
        let frame = renderer
            .render(gl, &mut self.fonts, &self.grid, snap, &params)
            .expect("GL frame");
        renderer.reclaim(gl, frame.texture, frame.fence);
        Some(frame.stats)
    }

    fn frame_budget(&self) -> (usize, usize) {
        self.budget
    }
}
