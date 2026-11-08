//! Fixture of the frame image, counter and row tests: a surfaceless EGL context on llvmpipe,
//! the bundled fonts, one `Renderer`, and helpers to build snapshots and probe pixels.

#![allow(dead_code)]

use tililix_render::font::registry::GridHandle;
use tililix_render::font::system::FontSystem;
use tililix_render::frame::{FrameRenderer, Renderer};
use tililix_render::gl::{Gl, GlApi};
use tililix_render::testing::{Driver, EglHarness};
use tililix_render::types::{
    CellMetrics, CursorStyle, FeatureSetId, FontRenderOptions, FontSpec, FrameParams, FrameStats,
    HintStyle, RenderError, RenderedFrame, SearchColors, SrgbAlpha, StackStep, TargetId,
    UnfocusedEffects,
};
use tililix_vt::snapshot::{SearchHighlights, SelectionSpan, Snapshot, SpanBasis};
use tililix_vt::Terminal;

use crate::font_common;
use crate::golden_common::{self, Image};

/// Scheme background pushed as the pane background unless a test tints it.
pub const BACKGROUND: [u8; 3] = [0x1e, 0x1e, 0x2e];
/// Scheme foreground, set as the terminal's default fg.
pub const FOREGROUND: [u8; 3] = [0xcd, 0xd6, 0xf4];
/// Selection colour of every fixture frame.
pub const SELECTION: SrgbAlpha = SrgbAlpha {
    rgb: [0x66, 0x99, 0xff],
    alpha: 0.3,
};

/// `SearchColors::default()` match box.
pub const MATCH_BG: [u8; 3] = [0xFF, 0xE0, 0x82];
/// `SearchColors::default()` current-match box.
pub const SELECTED_BG: [u8; 3] = [0xF2, 0xA5, 0x7E];

/// Sets search highlights in scrollback-absolute spans on `snap`'s own, fresh basis.
pub fn highlight(snap: &mut Snapshot, matches: &[SelectionSpan], selected: Option<SelectionSpan>) {
    let basis = SpanBasis {
        total: snap.viewport().total,
        origin: snap.origin(),
        screen: snap.screen_key(),
    };
    snap.set_search(SearchHighlights {
        matches: matches.to_vec(),
        selected,
        basis,
    });
}

/// Three 1×1 Kitty images: red below the backgrounds over columns 0–1, green below the text
/// in column 3, blue above the text in column 6. The cursor does not move (`C=1`).
pub const KITTY_LAYERS: [&[u8]; 3] = [
    b"\x1b[1;1H\x1b_Ga=T,f=32,s=1,v=1,c=2,r=1,i=1,z=-1073741825,C=1,q=2;/wAA/w==\x1b\\",
    b"\x1b[1;4H\x1b_Ga=T,f=32,s=1,v=1,c=1,r=1,i=2,z=-1,C=1,q=2;AP8A/w==\x1b\\",
    b"\x1b[1;7H\x1b_Ga=T,f=32,s=1,v=1,c=1,r=1,i=3,z=1,C=1,q=2;AAD//w==\x1b\\",
];

/// One GL context, font owner, grid entry and renderer, as a pane on the main thread has.
pub struct Fixture {
    pub api: GlApi,
    harness: EglHarness,
    pub fonts: FontSystem,
    pub grid: GridHandle,
    pub renderer: Renderer,
    pub metrics: CellMetrics,
    pub feature_set: FeatureSetId,
    pub scale: f64,
}

impl Fixture {
    /// `family` at `points` (96 dpi, scale 1) on llvmpipe.
    pub fn new(api: GlApi, family: &str, points: f64) -> Self {
        Self::with_scale(api, family, points, 1.0)
    }

    /// `family` at `points`, 96 dpi × `scale`, on llvmpipe.
    pub fn with_scale(api: GlApi, family: &str, points: f64, scale: f64) -> Self {
        font_common::init();
        let harness = EglHarness::new(api, Driver::Software).expect("surfaceless EGL context");
        let mut fonts = FontSystem::new();
        fonts.set_max_texture_size(harness.gl().caps().max_texture_size);
        let options = FontRenderOptions {
            hint_style: HintStyle::Slight,
        };
        let grid = fonts
            .acquire(&FontSpec::new(family, points, 96.0, scale, options))
            .expect("bundled font");
        let metrics = fonts.metrics(&grid);
        let feature_set = fonts.intern_features(&grid, &[], true);
        Self {
            api,
            harness,
            fonts,
            grid,
            renderer: Renderer::new(),
            metrics,
            feature_set,
            scale,
        }
    }

    pub fn gl(&self) -> &Gl {
        self.harness.gl()
    }

    /// A terminal with the fixture's device cell size and the scheme default colours.
    pub fn terminal(&self, rows: usize, cols: usize) -> Terminal {
        self.scrollback_terminal(rows, cols, 0)
    }

    /// `terminal` keeping `scrollback` lines of history.
    pub fn scrollback_terminal(&self, rows: usize, cols: usize, scrollback: usize) -> Terminal {
        let mut term = if scrollback == 0 {
            Terminal::without_scrollback(rows, cols)
        } else {
            Terminal::new(rows, cols, scrollback)
        }
        .expect("terminal");
        term.set_cell_size(self.metrics.width, self.metrics.height);
        let t = |c: [u8; 3]| (c[0], c[1], c[2]);
        term.set_default_colors(t(FOREGROUND), t(BACKGROUND), None, &[]);
        term
    }

    /// `terminal` with Kitty graphics enabled (1 MiB storage).
    pub fn kitty_terminal(&self, rows: usize, cols: usize) -> Terminal {
        let mut term = self.terminal(rows, cols);
        tililix_vt::enable_kitty_graphics(&mut term, 1 << 20).expect("kitty graphics");
        term
    }

    /// Grid exactly filling the surface, focused, cursor hidden, no inset, opaque background.
    pub fn params(&self, snap: &Snapshot) -> FrameParams {
        let n = |v: usize| u32::try_from(v).expect("grid fits u32");
        FrameParams {
            size_px: (
                n(snap.cols()) * self.metrics.width,
                n(snap.rows()) * self.metrics.height,
            ),
            scale: self.scale,
            top_inset_px: 0,
            focused: true,
            cursor_visible: false,
            cursor_style: CursorStyle::Block,
            selection_color: SELECTION,
            hovered_url: Vec::new(),
            unfocused: UnfocusedEffects::default(),
            background: SrgbAlpha {
                rgb: BACKGROUND,
                alpha: 1.0,
            },
            ligatures: true,
            feature_set: self.feature_set,
            preedit: None,
            search_colors: SearchColors::default(),
            shader: None,
        }
    }

    /// Switches the fixture to `family` at `points` (same scale): a new grid entry, its
    /// metrics and its default feature set, as a font change in the preferences does.
    pub fn set_font(&mut self, family: &str, points: f64) {
        let options = FontRenderOptions {
            hint_style: HintStyle::Slight,
        };
        self.grid = self
            .fonts
            .acquire(&FontSpec::new(family, points, 96.0, self.scale, options))
            .expect("bundled font");
        self.metrics = self.fonts.metrics(&self.grid);
        self.feature_set = self.fonts.intern_features(&self.grid, &[], true);
    }

    /// Draws `snap` with a fresh renderer (no row state), then restores the fixture's own:
    /// what an incremental frame must equal.
    pub fn draw_fresh(&mut self, snap: &Snapshot, params: &FrameParams) -> Image {
        let own = std::mem::take(&mut self.renderer);
        let (_, img) = self.draw(snap, params);
        let fresh = std::mem::replace(&mut self.renderer, own);
        let mut fresh = fresh;
        fresh
            .destroy(self.harness.gl())
            .into_iter()
            .for_each(|t| t.delete(self.harness.gl()));
        img
    }

    /// Interns the default feature list with ligatures on or off.
    pub fn features(&mut self, ligatures: bool) -> FeatureSetId {
        self.fonts.intern_features(&self.grid, &[], ligatures)
    }

    pub fn try_render(
        &mut self,
        snap: &Snapshot,
        params: &FrameParams,
    ) -> Result<RenderedFrame, RenderError> {
        self.renderer
            .render(self.harness.gl(), &mut self.fonts, &self.grid, snap, params)
    }

    /// One frame; its texture stays held (as by GDK) until `reclaim`.
    pub fn render(&mut self, snap: &Snapshot, params: &FrameParams) -> RenderedFrame {
        self.try_render(snap, params).expect("frame renders")
    }

    /// GDK's release of `frame`.
    pub fn reclaim(&mut self, frame: RenderedFrame) {
        self.renderer
            .reclaim(self.harness.gl(), frame.texture, frame.fence);
    }

    /// Renders and releases at once; the frame's counters.
    pub fn frame(&mut self, snap: &Snapshot, params: &FrameParams) -> FrameStats {
        let frame = self.render(snap, params);
        let stats = frame.stats;
        self.reclaim(frame);
        stats
    }

    /// Renders, reads the texture back (premultiplied RGBA8, top-down), releases it.
    pub fn draw(&mut self, snap: &Snapshot, params: &FrameParams) -> (FrameStats, Image) {
        let frame = self.render(snap, params);
        let (width, height) = frame.size_px;
        let pixels = self
            .harness
            .read_rgba(frame.texture, frame.size_px)
            .expect("read back");
        let stats = frame.stats;
        self.reclaim(frame);
        (
            stats,
            Image {
                width,
                height,
                channels: 4,
                pixels,
            },
        )
    }

    /// `render_shaded` through `steps`; the texture stays held until `reclaim`.
    pub fn try_render_shaded(
        &mut self,
        snap: &Snapshot,
        params: &FrameParams,
        steps: &[StackStep],
    ) -> Result<RenderedFrame, RenderError> {
        self.renderer.render_shaded(
            self.harness.gl(),
            &mut self.fonts,
            &self.grid,
            snap,
            params,
            steps,
        )
    }

    /// One shaded frame, released at once; its counters.
    pub fn frame_shaded(
        &mut self,
        snap: &Snapshot,
        params: &FrameParams,
        steps: &[StackStep],
    ) -> FrameStats {
        let frame = self
            .try_render_shaded(snap, params, steps)
            .expect("shaded frame renders");
        let stats = frame.stats;
        self.reclaim(frame);
        stats
    }

    /// One shaded frame read back (bytes as stored, top-down) and released.
    pub fn draw_shaded(
        &mut self,
        snap: &Snapshot,
        params: &FrameParams,
        steps: &[StackStep],
    ) -> (FrameStats, Image) {
        let frame = self
            .try_render_shaded(snap, params, steps)
            .expect("shaded frame renders");
        let img = self.read(&frame);
        let stats = frame.stats;
        self.reclaim(frame);
        (stats, img)
    }

    /// `frame`'s texture read back, top-down, bytes as stored.
    pub fn read(&self, frame: &RenderedFrame) -> Image {
        let (width, height) = frame.size_px;
        let pixels = self
            .harness
            .read_rgba(frame.texture, frame.size_px)
            .expect("read back");
        Image {
            width,
            height,
            channels: 4,
            pixels,
        }
    }

    pub fn hide(&mut self, keep: Option<TargetId>) {
        self.renderer.hide(self.harness.gl(), keep);
    }

    pub fn context_lost(&mut self) {
        self.renderer.context_lost();
    }

    /// Destroys the renderer; returns how many textures it handed back as still lent to
    /// GDK, after deleting them (the presenter's job once GDK releases them).
    pub fn destroy(&mut self) -> usize {
        let lent = self.renderer.destroy(self.harness.gl());
        let count = lent.len();
        lent.into_iter().for_each(|t| t.delete(self.harness.gl()));
        count
    }

    /// Pixel (1, 1) inside cell (row, col), below the inset.
    pub fn corner(&self, p: &FrameParams, row: u32, col: u32) -> (u32, u32) {
        (
            col * self.metrics.width + 1,
            p.top_inset_px + row * self.metrics.height + 1,
        )
    }

    /// Centre pixel of cell (row, col), below the inset.
    pub fn center(&self, p: &FrameParams, row: u32, col: u32) -> (u32, u32) {
        let m = self.metrics;
        (
            col * m.width + m.width / 2,
            p.top_inset_px + row * m.height + m.height / 2,
        )
    }

    /// Pixels of cell (row, col) that satisfy `f`.
    pub fn in_cell(
        &self,
        p: &FrameParams,
        img: &Image,
        row: u32,
        col: u32,
        f: impl Fn([u8; 4]) -> bool,
    ) -> usize {
        let m = self.metrics;
        let (x0, y0) = (col * m.width, p.top_inset_px + row * m.height);
        (y0..y0 + m.height)
            .flat_map(|y| (x0..x0 + m.width).map(move |x| (x, y)))
            .filter(|&xy| f(px(img, xy)))
            .count()
    }
}

/// Refreshes `snap` in place from `term` after feeding `bytes`, as the widget does each frame,
/// so row generations advance instead of starting over.
pub fn refresh(term: &mut Terminal, snap: &mut Snapshot, bytes: &[u8]) {
    term.feed(bytes);
    let render = term.render_handle();
    let mut guard = render.lock();
    term.begin_snapshot(&mut guard, snap);
    guard.finish_snapshot(snap);
}

/// Premultiplied RGBA at (x, y).
pub fn px(img: &Image, (x, y): (u32, u32)) -> [u8; 4] {
    let i = ((y * img.width + x) * 4) as usize;
    [
        img.pixels[i],
        img.pixels[i + 1],
        img.pixels[i + 2],
        img.pixels[i + 3],
    ]
}

/// Every channel of `a` within `tol` of `b`.
pub fn near(a: [u8; 4], b: [u8; 4], tol: u8) -> bool {
    a.iter().zip(b).all(|(x, y)| x.abs_diff(y) <= tol)
}

/// `rgb` with full alpha.
pub fn opaque(rgb: [u8; 3]) -> [u8; 4] {
    [rgb[0], rgb[1], rgb[2], 255]
}

/// The read-back value of straight sRGB `rgb` at `alpha` (premultiplied in sRGB space).
pub fn premul(rgb: [u8; 3], alpha: f32) -> [u8; 4] {
    let m = |c: u8| (f32::from(c) * alpha).round() as u8;
    [
        m(rgb[0]),
        m(rgb[1]),
        m(rgb[2]),
        (alpha * 255.0).round() as u8,
    ]
}

/// Luma 0–255 of a pixel, alpha ignored.
pub fn luma(p: [u8; 4]) -> u32 {
    (2126 * u32::from(p[0]) + 7152 * u32::from(p[1]) + 722 * u32::from(p[2])) / 10_000
}

/// Compares with `goldens/frame/<name>.png`. In update mode the first call of the process
/// (the GLES 3.0 run, `apis_under_test` order) writes the golden and the GL 3.3 run checks it.
pub fn assert_frame_golden(name: &str, img: &Image) {
    golden_common::assert_golden("frame", name, img, golden_common::GL);
}
