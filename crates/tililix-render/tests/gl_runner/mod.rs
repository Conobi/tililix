//! GL scene runner of the measurement tests: `Renderer` per pane on surfaceless EGL with the
//! machine's driver (`Driver::Default`, mesa_glthread off) and one shared `FontSystem`.
//! Includers declare `font_common` and `scene_common` at their root.

#![allow(dead_code)]

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use tililix_render::shader::inputs::PaneInputs;
use tililix_render::shader::library::{ShaderLibrary, ShaderStatus};
use tililix_render::shader::source::validate;
use tililix_render::types::{AgeInputs, ShaderFrame, SlotId, StackEntry, StackStep};

use tililix_render::compat::Snapshot;
use tililix_render::font::registry::GridHandle;
use tililix_render::font::system::FontSystem;
use tililix_render::frame::{FrameRenderer, Renderer};
use tililix_render::gl::GlApi;
use tililix_render::testing::{Driver, EglHarness};
use tililix_render::types::{
    CellMetrics, CursorStyle, FeatureSetId, FontRenderOptions, FontSpec, FrameParams, FrameStats,
    GlError, HintStyle, SearchColors, SrgbAlpha, UnfocusedEffects,
};

use crate::font_common;
use crate::scene_common::{SceneRenderer, MEASURED_FRAMES, SCENE_FONT, WARMUP_FRAMES};

/// One Tililix shader every pane of a measurement runs; the library keeps its program alive.
struct Shaded {
    lib: ShaderLibrary,
    steps: Vec<StackStep>,
    entries: Vec<StackEntry>,
}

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
    shaded: Option<Shaded>,
    /// Pane clock, µs; advances 16.667 ms per shaded frame.
    pub clock_us: i64,
    /// Last key press handed to shaded frames, as the key age and the typed-key instant.
    pub key_us: Option<i64>,
    /// GPU time of each frame that reported one (the previous frame's), ns.
    pub gpu_ns: Vec<u64>,
    /// Reads each frame back before releasing it, so its GPU time arrives: llvmpipe answers
    /// timer queries only once the frame's work has run. Off for CPU measurements.
    pub read_back: bool,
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
            shaded: None,
            clock_us: 1_000_000_000,
            key_us: None,
            gpu_ns: Vec::new(),
            read_back: false,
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

    /// Every later frame runs the Tililix shader `text` (None: unshaded). Panics when it does
    /// not build within 20 s.
    pub fn set_shader(&mut self, text: Option<&str>) {
        self.shaded = text.map(|text| {
            static NEXT: AtomicU64 = AtomicU64::new(1 << 40);
            let gl = self.harness.gl();
            let source = Arc::new(validate(text.as_bytes().to_vec()).expect("valid shader"));
            let mut lib = ShaderLibrary::new(gl.caps());
            let shader = lib.request(gl, &source);
            let deadline = Instant::now() + Duration::from_secs(20);
            loop {
                lib.poll(gl);
                match lib.status(shader) {
                    ShaderStatus::Compiling => {
                        assert!(
                            Instant::now() < deadline,
                            "shader still compiling after 20 s"
                        );
                        std::thread::sleep(Duration::from_millis(2));
                    }
                    ShaderStatus::Ready => break,
                    ShaderStatus::Failed(failure) => panic!("shader failed: {failure:?}"),
                }
            }
            let slot = SlotId(NEXT.fetch_add(1, Ordering::Relaxed));
            let program = lib.program(shader).expect("ready program");
            Shaded {
                lib,
                steps: vec![StackStep { slot, program }],
                entries: vec![StackEntry { slot, shader }],
            }
        });
    }

    /// Whether the context measures GPU time.
    pub fn timer_query(&self) -> bool {
        self.harness.gl().caps().timer_query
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
            search_colors: SearchColors::default(),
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

    /// Renders the pane (through the shader set by `set_shader`, if any), reads it back when
    /// `read_back` is on, and releases its texture at once, as GDK does a frame later.
    fn frame(&mut self, pane: usize, snap: &Snapshot) -> Option<FrameStats> {
        let mut params = self.params(snap);
        let gl = self.harness.gl();
        let renderer = &mut self.panes[pane];
        let frame = match &self.shaded {
            Some(shaded) => {
                self.clock_us += 16_667;
                params.shader = Some(ShaderFrame {
                    stack: shaded.entries.clone(),
                    anim_seq: u64::try_from(self.clock_us).unwrap_or(0),
                    frame_time: Duration::from_micros(
                        u64::try_from(self.clock_us - 1_000_000_000).unwrap_or(0),
                    ),
                    now_us: self.clock_us,
                    inputs: PaneInputs {
                        key_us: self.key_us,
                        ..PaneInputs::default()
                    },
                    age: AgeInputs {
                        typed_key_us: self.key_us,
                        ..AgeInputs::default()
                    },
                });
                renderer.render_shaded(
                    gl,
                    &mut self.fonts,
                    &self.grid,
                    snap,
                    &params,
                    &shaded.steps,
                )
            }
            None => renderer.render(gl, &mut self.fonts, &self.grid, snap, &params),
        }
        .expect("GL frame");
        if let Some(ns) = frame.stats.gpu_time_ns {
            self.gpu_ns.push(ns);
        }
        if self.read_back {
            self.harness
                .read_rgba(frame.texture, frame.size_px)
                .expect("read back");
        }
        renderer.reclaim(gl, frame.texture, frame.fence);
        Some(frame.stats)
    }

    fn frame_budget(&self) -> (usize, usize) {
        self.budget
    }
}
