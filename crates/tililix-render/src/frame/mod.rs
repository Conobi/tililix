//! Frame building for one pane: per-row instance state, colour rules, overlays, Kitty images
//! and the draw sequence into a texture of the pane's presentation pool.
//!
//! Owner thread only; every method taking a `&Gl` needs that context current.

pub use crate::types::{FrameParams, FrameStats, RenderError, RenderedFrame};

pub mod age;
mod colors;
pub mod grid;
mod kitty;
mod moves;
mod overlay;
mod pool;
mod preedit;
mod rows;
mod search;

use std::marker::PhantomData;
use std::ops::Range;

use crate::compat::{CursorShape, SearchRun, Snapshot};
use tililix_engine::graphics::display::geometry::Layer;
use tililix_engine::graphics::resolve::{KittyFrame, ResolvedPlacement};

use crate::font::registry::GridHandle;
use crate::font::shape::{CellInput, ShapedGlyph};
use crate::font::system::FontSystem;
use crate::gl::buffers::{Instance, InstanceBuffer};
use crate::gl::instances::{BgInstance, GlyphInstance, ImageInstance};
use crate::gl::paint::{premultiplied_linear, FrameUniforms, PaintStats, Painter};
use crate::gl::targets::{PresentTexture, SceneTarget};
use crate::gl::Gl;
use crate::shader::inputs::{pane_block, FrameFacts, TypedCells};
use crate::shader::library::StackProgram;
use crate::shader::stack::{self, Drawn, PaneStack, Shape, StackError, TililixInputs};
use crate::shader::tililix::{TililixFunction, TililixLayout};
use crate::shader::uniforms::{
    CursorQuad, ShaderUniforms, UniformInputs, UniformState, STD140_SIZE,
};
use crate::types::{
    AtlasFormat, CauseSet, CellMetrics, CursorStyle, FeatureSetId, FenceHandle, FrameKey, GlError,
    GridId, PaneMemory, PresentMode, ShaderFrame, SlotId, SrgbAlpha, StackStep, TargetId,
    UnfocusedEffects,
};
use colors::FramePalette;
use grid::GridView;
use moves::{MoveFrame, Moves};
use rows::RowState;

/// A transparent clear: the text and cursor pictures start empty.
const TRANSPARENT: SrgbAlpha = SrgbAlpha {
    rgb: [0, 0, 0],
    alpha: 0.0,
};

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
    /// A target lent to GDK when `context_lost` ran is forgotten here without a GL call, so
    /// callers pass every release on, whatever context it was drawn on.
    fn reclaim(&mut self, gl: &Gl, target: TargetId, fence: FenceHandle);
    /// Hidden: frees the scene target, pool textures not lent to GDK except `keep`, row
    /// state, instance buffers, Kitty textures, the cell grid. The shared atlas is untouched.
    fn hide(&mut self, gl: &Gl, keep: Option<TargetId>);
    /// The context is gone: forget every GL handle without a GL call; the next render recreates.
    fn context_lost(&mut self);
    /// Pane disposed: deletes everything except the presentation textures still lent to
    /// GDK, which it returns; the caller deletes each when GDK releases it.
    fn destroy(&mut self, gl: &Gl) -> Vec<PresentTexture>;
    /// What the pane holds now.
    fn memory(&self) -> PaneMemory;
    /// The encoding of the next frames; free textures of the other format are not reused.
    fn set_present_mode(&mut self, mode: PresentMode);
    /// `render` through `stack` (programs linked on this context, list order) when
    /// `params.shader` is Some: pane-sized pictures, the steps, one composite. The default
    /// ignores the stack and renders unshaded.
    fn render_shaded(
        &mut self,
        gl: &Gl,
        fonts: &mut FontSystem,
        grid: &GridHandle,
        snapshot: &Snapshot,
        params: &FrameParams,
        stack: &[StackStep],
    ) -> Result<RenderedFrame, RenderError> {
        let _ = stack;
        self.render(gl, fonts, grid, snapshot, params)
    }
}

/// One pane's GL objects and per-row CPU state. Owner thread only (`!Send`).
pub struct Renderer {
    /// Encoding of the next frame; pool textures carry the one they were allocated for.
    mode: PresentMode,
    /// `PresentMode::FinalPass` only.
    scene: Option<SceneTarget>,
    pool: pool::Pool,
    bg_buf: Option<InstanceBuffer<BgInstance>>,
    glyph_buf: Option<InstanceBuffer<GlyphInstance>>,
    rows: Vec<RowState>,
    /// Viewport cell of the cursor at the last frame, whatever its visibility.
    cursor_at: Option<(usize, usize)>,
    /// Glyph-buffer range of the preedit overlay in the last upload; a stack frame draws it
    /// over its output, also when it reuses its pictures.
    preedit: Range<u32>,
    /// Device size of the last frame.
    size_px: Option<(u32, u32)>,
    /// Snapshot generation the row state reflects; None forces a full rebuild.
    seen: Option<u64>,
    /// Frame-wide inputs of the row state; None forces a full rebuild.
    inputs: Option<FrameInputs>,
    scratch: Scratch,
    images: kitty::ImageCache,
    /// Cell grid the shaders read; synced only for a stack that reads it.
    cell_grid: grid::CellGrid,
    /// Some(keep) while hidden: released textures other than keep are deleted.
    hidden: Option<Option<TargetId>>,
    /// The shader stack: pane-sized pictures, uniform buffers, per-slot state, failure counts.
    stack: PaneStack,
    /// Letter moves and warps of stack frames (their targets and cursor track).
    moves: Moves,
    /// Ghostty's uniform history: advances on rendered shader frames only and survives hide,
    /// context loss and path switches, so `iFrame` and the cursor tracks never restart.
    uniforms: UniformState,
    /// Snapshot generation of the last shader frame.
    uniform_generation: Option<u64>,
    _owner_thread: PhantomData<*const ()>,
}

/// Buffers reused from frame to frame (row colours, shaped glyphs, concatenated instances).
#[derive(Default)]
struct Scratch {
    colors: Vec<colors::CellColors>,
    shaped: Vec<ShapedGlyph>,
    bg: Vec<BgInstance>,
    glyphs: Vec<GlyphInstance>,
    /// The preedit overlay's quads, built before the atlas sync (`build_preedit`).
    preedit: Vec<GlyphInstance>,
    dirty: Vec<bool>,
    /// Per cell of the row being rebuilt: the x extent of its own ink (`rows::anchor_clusters`).
    inked: Vec<Option<(i64, i64)>>,
    /// Shaping input of one row; empty between frames (its cells borrow the snapshot).
    cells_in: Vec<CellInput<'static>>,
    /// Search highlight of each cell of the row being assembled.
    marks: Vec<search::Mark>,
    /// Search boxes of the frame being assembled, appended after every row background.
    search_bg: Vec<BgInstance>,
}

impl Scratch {
    /// Heap bytes held (capacity, not length).
    fn bytes(&self) -> u64 {
        use std::mem::size_of;
        (self.colors.capacity() * size_of::<colors::CellColors>()
            + self.shaped.capacity() * size_of::<ShapedGlyph>()
            + self.bg.capacity() * size_of::<BgInstance>()
            + self.glyphs.capacity() * size_of::<GlyphInstance>()
            + self.preedit.capacity() * size_of::<GlyphInstance>()
            + self.dirty.capacity()
            + self.inked.capacity() * size_of::<Option<(i64, i64)>>()
            + self.cells_in.capacity() * size_of::<CellInput<'static>>()
            + self.marks.capacity() * size_of::<search::Mark>()
            + self.search_bg.capacity() * size_of::<BgInstance>()) as u64
    }
}

/// Glyph-buffer ranges of one frame, in draw order.
struct Ranges {
    text: Range<u32>,
    selection: Range<u32>,
    url: Range<u32>,
    preedit: Range<u32>,
    cursor: Range<u32>,
}

/// The borrowed inputs of one frame.
#[derive(Clone, Copy)]
struct Inputs<'a> {
    grid: &'a GridHandle,
    snapshot: &'a Snapshot,
    params: &'a FrameParams,
    /// Scheme-coloured cells draw no background (`FramePalette::cell`).
    pond: bool,
    /// The snapshot's `search::sorted_runs`, read once per frame.
    highlights: &'a [SearchRun],
}

/// One shaded frame's borrowed inputs.
#[derive(Clone, Copy)]
struct StackFrame<'a> {
    grid: &'a GridHandle,
    snapshot: &'a Snapshot,
    params: &'a FrameParams,
    shader: &'a ShaderFrame,
    steps: &'a [StackStep],
    /// The snapshot's `search::sorted_runs`, read once per frame.
    highlights: &'a [SearchRun],
}

/// Inputs shared by every row built in one frame.
struct RowCtx<'s> {
    grid: &'s GridHandle,
    features: FeatureSetId,
    snap: &'s Snapshot,
    metrics: CellMetrics,
    palette: &'s FramePalette,
    cursor: Option<(usize, usize)>,
    /// Scheme-coloured cells draw no background.
    pond: bool,
}

/// Everything every row's instances depend on besides its cells; any change rebuilds all rows.
#[derive(Debug, Clone, Copy, PartialEq)]
struct FrameInputs {
    grid: GridId,
    epoch: u32,
    metrics: CellMetrics,
    colours_gen: u64,
    reverse_video: bool,
    background: SrgbAlpha,
    feature_set: FeatureSetId,
    ligatures: bool,
    effects: UnfocusedEffects,
    pond: bool,
    size_px: (u32, u32),
    rows: usize,
    cols: usize,
}

impl Renderer {
    /// Holds no GL object until the first `render`.
    pub fn new() -> Self {
        Self {
            mode: PresentMode::FinalPass,
            scene: None,
            pool: pool::Pool::default(),
            bg_buf: None,
            glyph_buf: None,
            rows: Vec::new(),
            cursor_at: None,
            preedit: 0..0,
            size_px: None,
            seen: None,
            inputs: None,
            scratch: Scratch::default(),
            images: kitty::ImageCache::default(),
            cell_grid: grid::CellGrid::default(),
            hidden: None,
            stack: PaneStack::new(),
            moves: Moves::default(),
            uniforms: UniformState::new(),
            uniform_generation: None,
            _owner_thread: PhantomData,
        }
    }

    /// Drops the per-row CPU state; the next frame rebuilds every row.
    fn forget_rows(&mut self) {
        self.rows = Vec::new();
        self.scratch = Scratch::default();
        self.inputs = None;
        self.seen = None;
        self.cursor_at = None;
        self.preedit = 0..0;
    }

    /// (Re)creates the scene target at `size_px` for a final-pass frame; a direct frame frees it.
    fn ensure_scene(
        &mut self,
        gl: &Gl,
        size_px: (u32, u32),
        stats: &mut FrameStats,
    ) -> Result<(), GlError> {
        let wanted = self.mode == PresentMode::FinalPass;
        if self
            .scene
            .as_ref()
            .is_some_and(|s| !wanted || s.size_px() != size_px)
        {
            if let Some(old) = self.scene.take() {
                old.delete(gl);
            }
        }
        if wanted && self.scene.is_none() {
            let scene = SceneTarget::new(gl, size_px)?;
            stats.texture_allocations += 1;
            stats.texture_bytes_allocated += scene.bytes();
            self.scene = Some(scene);
        }
        Ok(())
    }

    /// Rebuilds the rows `snap` rewrote since the last frame (all of them on the first frame,
    /// on a grid-size change or for a snapshot older than the one last drawn), plus the rows
    /// the cursor entered or left (its cell is its own shaping run, visible or not); every row
    /// when a frame-wide input changed (grid entry, atlas epoch, metrics, default colours,
    /// DECSCNM, background, features, ligatures, effects, size, pond switch). Restarts once, rebuilding
    /// every row, when the atlas resets mid-frame. Returns how many rows were rebuilt.
    fn update_rows(
        &mut self,
        fonts: &mut FontSystem,
        inputs: &Inputs<'_>,
        metrics: CellMetrics,
        palette: &FramePalette,
    ) -> u32 {
        let Inputs {
            grid,
            snapshot: snap,
            params,
            pond,
            ..
        } = *inputs;
        let (rows, cols) = (snap.rows(), snap.cols());
        let cursor = snap
            .cursor()
            .filter(|c| c.row < rows && c.col < cols)
            .map(|c| (c.row, c.col));
        let seen = self.seen.filter(|&s| snap.generation() >= s);
        let inputs = FrameInputs {
            grid: grid.id(),
            epoch: fonts.epoch(grid),
            metrics,
            colours_gen: snap.colors().colours_gen,
            reverse_video: snap.modes().reverse_video,
            background: params.background,
            feature_set: params.feature_set,
            ligatures: params.ligatures,
            effects: palette.effects(),
            pond,
            size_px: params.size_px,
            rows,
            cols,
        };
        let full = seen.is_none() || self.inputs != Some(inputs);
        let dirty = &mut self.scratch.dirty;
        dirty.clear();
        dirty.resize(rows, full);
        if let (false, Some(seen)) = (full, seen) {
            for row in snap.rows_changed_since(seen) {
                if let Some(d) = dirty.get_mut(row) {
                    *d = true;
                }
            }
            if cursor != self.cursor_at {
                for (row, _) in [cursor, self.cursor_at].into_iter().flatten() {
                    if let Some(d) = dirty.get_mut(row) {
                        *d = true;
                    }
                }
            }
        }
        self.rows.resize_with(rows, RowState::default);
        let ctx = RowCtx {
            grid,
            features: params.feature_set,
            snap,
            metrics,
            palette,
            cursor,
            pond,
        };
        let mut cells_in = recycle(std::mem::take(&mut self.scratch.cells_in));
        cells_in.reserve(cols);
        let mut rebuilt = 0;
        for row in 0..rows {
            if self.scratch.dirty[row] {
                self.build_row(fonts, &ctx, row, &mut cells_in);
                rebuilt += 1;
            }
        }
        let epoch = fonts.epoch(grid);
        if epoch != inputs.epoch {
            // The atlas reset while this frame rasterised: every rect built so far is stale.
            // FontSystem draws nothing on a second overflow in the same frame, so this runs once.
            for row in 0..rows {
                self.build_row(fonts, &ctx, row, &mut cells_in);
            }
            rebuilt = rows;
        }
        self.scratch.cells_in = recycle(cells_in);
        self.inputs = Some(FrameInputs { epoch, ..inputs });
        self.seen = Some(snap.generation());
        self.cursor_at = cursor;
        idx(rebuilt)
    }

    /// Rebuilds one row: background runs, then underline, glyphs and strikethrough quads, each
    /// anchored to its glyph cluster's first cell under a Tililix stack (only letter moves read
    /// the anchors; unshaded rows skip the work).
    fn build_row<'s>(
        &mut self,
        fonts: &mut FontSystem,
        ctx: &RowCtx<'s>,
        row: usize,
        cells_in: &mut Vec<CellInput<'s>>,
    ) {
        let cells = ctx.snap.screen().row(row);
        let colors = &mut self.scratch.colors;
        colors.clear();
        colors.extend(cells.iter().map(|cell| ctx.palette.cell(cell, ctx.pond)));
        let Some(state) = self.rows.get_mut(row) else {
            return;
        };
        state.clear();
        rows::backgrounds(row, colors, &mut state.bg);
        if ctx.palette.redacted() {
            rows::redacted_blocks(row, cells, colors, &ctx.metrics, state);
            if ctx.pond {
                rows::anchor_clusters(cells, &ctx.metrics, &mut self.scratch.inked, state);
            }
            return;
        }
        let cursor_col = ctx.cursor.and_then(|(r, c)| (r == row).then_some(c));
        rows::cell_inputs(cells, colors, cursor_col, cells_in);
        let shaped = &mut self.scratch.shaped;
        shaped.clear();
        fonts.shape_row(ctx.grid, ctx.features, cells_in, shaped);
        rows::decorations(
            row,
            cells,
            colors,
            &ctx.metrics,
            rows::Decoration::Underline,
            state,
        );
        rows::patterned_underlines(
            row,
            cells,
            colors,
            &ctx.metrics,
            &mut |key| fonts.glyph(ctx.grid, key),
            state,
        );
        rows::place_glyphs(
            row,
            shaped,
            colors,
            &ctx.metrics,
            &mut |key| fonts.glyph(ctx.grid, key),
            state,
        );
        rows::decorations(
            row,
            cells,
            colors,
            &ctx.metrics,
            rows::Decoration::Strikethrough,
            state,
        );
        // Anchors only matter to letter moves, which need a Tililix stack (pond on).
        if ctx.pond {
            rows::anchor_clusters(cells, &ctx.metrics, &mut self.scratch.inked, state);
        }
    }

    /// Rebuilds the preedit overlay's quads into `scratch.preedit`; empty without a preedit.
    fn build_preedit(
        &mut self,
        fonts: &mut FontSystem,
        inputs: &Inputs<'_>,
        metrics: &CellMetrics,
        palette: &FramePalette,
    ) {
        let Inputs {
            grid,
            snapshot,
            params,
            ..
        } = *inputs;
        let out = &mut self.scratch.preedit;
        out.clear();
        if let Some(overlay) = params.preedit.as_ref() {
            preedit::build(
                fonts,
                grid,
                params.feature_set,
                overlay,
                (snapshot.rows(), snapshot.cols()),
                metrics,
                params.scale,
                preedit::PreeditColors::new(palette, params.selection_color),
                out,
            );
        }
    }

    /// Concatenates the rows' instances, then the search boxes after every row background
    /// (one per stretch of equal highlight). Glyphs in highlighted cells take the highlight
    /// colours, then selected glyphs get the selection blended into their `bg`. Then it
    /// appends selection, URL underline, the preedit overlay and the cursor quads (block
    /// cursor: then its cell's glyphs in the cell's background, over the cursor colour). No
    /// cursor quad is drawn while the preedit overlay drew anything. Returns glyph-buffer
    /// ranges in draw order.
    fn assemble(
        &mut self,
        snap: &Snapshot,
        params: &FrameParams,
        highlights: &[SearchRun],
        metrics: &CellMetrics,
        palette: &FramePalette,
        pond: bool,
    ) -> Ranges {
        let (rows, cols) = (snap.rows(), snap.cols());
        let selected = snap.visible_selection();
        let selection_color = colors::straight(params.selection_color);
        let search_colors = palette.search();
        let Scratch {
            bg,
            glyphs,
            preedit: preedit_quads,
            marks,
            search_bg,
            ..
        } = &mut self.scratch;
        bg.clear();
        glyphs.clear();
        search_bg.clear();
        for (row, state) in self.rows.iter().enumerate() {
            bg.extend_from_slice(&state.bg);
            let start = glyphs.len();
            glyphs.extend_from_slice(&state.glyphs);
            let row_runs = search::runs_in_row(highlights, row);
            if !row_runs.is_empty() {
                search::row_marks(row_runs, cols, marks);
                search::row_backgrounds(row, marks, &search_colors, search_bg);
                search::recolour(
                    &mut glyphs[start..],
                    &state.glyph_cells,
                    marks,
                    &search_colors,
                );
            }
            if let Some(span) = selected {
                overlay::select_under(
                    &mut glyphs[start..],
                    &state.glyph_cells,
                    row,
                    span,
                    rows,
                    cols,
                    selection_color,
                );
            }
        }
        bg.extend_from_slice(search_bg);
        let text = 0..idx(glyphs.len());
        if let Some(span) = selected {
            overlay::selection(span, rows, cols, metrics, selection_color, glyphs);
        }
        let selection = text.end..idx(glyphs.len());
        for &span in &params.hovered_url {
            let anchors = self
                .rows
                .get(span.0)
                .map_or(&[][..], |s| s.anchors.as_slice());
            overlay::url_underline(
                span,
                rows,
                cols,
                metrics,
                palette.default_fg(),
                anchors,
                glyphs,
            );
        }
        let url = selection.end..idx(glyphs.len());
        glyphs.extend_from_slice(preedit_quads);
        let preedit = url.end..idx(glyphs.len());
        // A preedit that drew stands in for the cursor; one that drew nothing (row past the
        // grid, every cell clipped) leaves it. `cursor_quad` still reports the cursor.
        let cursor_drawn = params.cursor_visible && preedit.is_empty();
        if let (true, Some((row, col))) = (cursor_drawn, self.cursor_at) {
            let cell = snap.screen().cell(row, col);
            let span = rows::span(cell);
            let lead = rows::lead_col(snap.screen().row(row), col);
            overlay::cursor(
                params.cursor_style,
                (row, col, span),
                lead,
                metrics,
                params.scale,
                palette.cursor(),
                glyphs,
            );
            if params.cursor_style == CursorStyle::Block {
                if let Some(state) = self.rows.get(row) {
                    let [r, g, b] = palette.cell(cell, pond).plain_bg;
                    overlay::recolored_glyphs(state, col, [r, g, b, 255], palette.cursor(), glyphs);
                }
            }
        }
        let cursor = preedit.end..idx(glyphs.len());
        Ranges {
            text,
            selection,
            url,
            preedit,
            cursor,
        }
    }

    /// Kitty below-bg, backgrounds (search boxes last), Kitty below-text, glyphs, Kitty
    /// above-text, selection, URL, preedit, cursor: everything after the clear. Backgrounds go
    /// before every glyph so ligature ink may spill into neighbour cells. Images are cropped to the grid so none
    /// paints over the inset strip or the slivers.
    fn paint_layers(
        &self,
        painter: &mut Painter<'_>,
        ranges: &Ranges,
        snapshot: &Snapshot,
        cell_px: (u32, u32),
    ) {
        self.paint_text(painter, ranges, snapshot, cell_px);
        if let Some(glyphs) = self.glyph_buf.as_ref() {
            draw_range(painter, glyphs, &ranges.preedit);
            draw_range(painter, glyphs, &ranges.cursor);
        }
    }

    /// `paint_layers` without the cursor: the text layer a Tililix stack lays over its
    /// background.
    fn paint_text(
        &self,
        painter: &mut Painter<'_>,
        ranges: &Ranges,
        snapshot: &Snapshot,
        cell_px: (u32, u32),
    ) {
        let kitty: &KittyFrame = snapshot.kitty();
        let grid_px = (
            idx(snapshot.cols()).saturating_mul(cell_px.0),
            idx(snapshot.rows()).saturating_mul(cell_px.1),
        );
        self.images
            .draw(painter, kitty, Layer::BelowBackground, cell_px, grid_px);
        if let Some(bg) = self.bg_buf.as_ref().filter(|_| !self.scratch.bg.is_empty()) {
            painter.backgrounds(bg);
        }
        self.images
            .draw(painter, kitty, Layer::BelowText, cell_px, grid_px);
        if let Some(glyphs) = self.glyph_buf.as_ref() {
            draw_range(painter, glyphs, &ranges.text);
        }
        self.images
            .draw(painter, kitty, Layer::AboveText, cell_px, grid_px);
        if let Some(glyphs) = self.glyph_buf.as_ref() {
            draw_range(painter, glyphs, &ranges.selection);
            draw_range(painter, glyphs, &ranges.url);
        }
    }

    /// Clear, `paint_layers`, then the final pass into `target` (a direct frame drew there).
    fn paint(
        &self,
        gl: &Gl,
        uniforms: &FrameUniforms,
        clear: SrgbAlpha,
        ranges: &Ranges,
        target: TargetId,
        snapshot: &Snapshot,
    ) -> Result<(FenceHandle, PaintStats), RenderError> {
        let missing = || RenderError::from(GlError::Other("frame targets missing".into()));
        let present = self.pool.texture(target).ok_or_else(missing)?;
        let mut painter = match self.mode {
            PresentMode::FinalPass => {
                let scene = self.scene.as_ref().ok_or_else(missing)?;
                Painter::begin(gl, scene, uniforms, clear)?
            }
            PresentMode::Direct => Painter::begin_direct(gl, present, uniforms, clear)?,
        };
        self.paint_layers(&mut painter, ranges, snapshot, uniforms.cell_px);
        painter.finish(present).map_err(RenderError::from)
    }

    /// Rows, the preedit overlay, atlas sync, overlays, instance uploads and Kitty textures:
    /// everything a scene draw reads. The overlay is built before the sync (its glyphs may be
    /// new) and again when the rows' rasterising reset the atlas under it.
    fn prepare(
        &mut self,
        gl: &Gl,
        fonts: &mut FontSystem,
        inputs: &Inputs<'_>,
        palette: &FramePalette,
        stats: &mut FrameStats,
    ) -> Result<Ranges, RenderError> {
        let Inputs {
            grid,
            snapshot,
            params,
            pond,
            highlights,
        } = *inputs;
        let metrics = fonts.metrics(grid);
        stats.rows_in_frame = idx(snapshot.rows());
        let epoch = fonts.epoch(grid);
        self.build_preedit(fonts, inputs, &metrics, palette);
        stats.rows_rebuilt = self.update_rows(fonts, inputs, metrics, palette);
        if fonts.epoch(grid) != epoch {
            self.build_preedit(fonts, inputs, &metrics, palette);
        }
        for format in [AtlasFormat::R8, AtlasFormat::Rgba8] {
            stats.upload_atlas_bytes += gl.sync_atlas(grid.id(), &fonts.atlas(grid, format))?;
            fonts.mark_synced(grid, format);
        }
        let ranges = self.assemble(snapshot, params, highlights, &metrics, palette, pond);
        self.preedit = ranges.preedit.clone();
        stats.upload_instance_bytes += upload(gl, &mut self.bg_buf, &self.scratch.bg)?;
        stats.upload_instance_bytes += upload(gl, &mut self.glyph_buf, &self.scratch.glyphs)?;
        self.images.sync(gl, snapshot.kitty(), stats)?;
        Ok(ranges)
    }

    /// Font counters, draw calls and what the pane holds after the frame.
    fn close_stats(&self, fonts: &mut FontSystem, stats: &mut FrameStats, paint: PaintStats) {
        let font = fonts.take_stats();
        stats.glyphs_rasterized = font.glyphs_rasterized;
        stats.atlas_growths = font.atlas_growths;
        stats.atlas_resets = font.atlas_resets;
        stats.shape_hits = font.shape_hits;
        stats.shape_misses = font.shape_misses;
        stats.draw_calls = paint.draw_calls;
        let memory = self.memory();
        stats.texture_bytes_resident = memory.texture_bytes + memory.image_texture_bytes;
        stats.image_texture_bytes = memory.image_texture_bytes;
    }

    /// One shaded frame: pool texture, the full-size scene of the unshaded path freed, slots
    /// that left the stack freed, then `draw_stack`.
    fn render_stack(
        &mut self,
        gl: &Gl,
        fonts: &mut FontSystem,
        frame: &StackFrame<'_>,
    ) -> Result<RenderedFrame, StackError> {
        let params = frame.params;
        let mut stats = FrameStats {
            frames_built: 1,
            ..FrameStats::default()
        };
        self.size_px = Some(params.size_px);
        let target = self
            .pool
            .acquire(gl, params.size_px, self.mode, &mut stats)?;
        if let Some(full) = self.scene.take() {
            full.delete(gl);
        }
        self.stack.retain_slots(gl, frame.steps);
        let (fence, paint) = self.draw_stack(gl, fonts, frame, target, &mut stats)?;
        // Empty unless a grid with ages on synced this frame or one that failed to draw.
        let births = self.cell_grid.take_births();
        self.pool.hold(target);
        self.hidden = None;
        self.close_stats(fonts, &mut stats, paint);
        Ok(RenderedFrame {
            texture: target,
            size_px: params.size_px,
            fence,
            stats,
            mode: self.mode,
            births,
        })
    }

    /// Pictures, uniforms, the stack's steps, the preedit overlay over their output and the
    /// composite into `target`. While a recent failure is being diagnosed, GL errors left by
    /// earlier work are drained first, so none is blamed on this frame's steps. A Ghostty-only
    /// stack paints its scene and runs its passes as the unshaded path's successor always did;
    /// a stack with a Tililix step goes through `draw_tililix`. One GPU timer query brackets
    /// it all: opened on entry, closed right after the composite and before the fence.
    fn draw_stack(
        &mut self,
        gl: &Gl,
        fonts: &mut FontSystem,
        frame: &StackFrame<'_>,
        target: TargetId,
        stats: &mut FrameStats,
    ) -> Result<(FenceHandle, PaintStats), StackError> {
        let gpu_time_ns = gl.timer_begin();
        if self.stack.diagnose() {
            if let Err(GlError::ContextLost) = gl.check_error() {
                return Err(GlError::ContextLost.into());
            }
        }
        let StackFrame {
            grid,
            snapshot,
            params,
            shader,
            steps,
            ..
        } = *frame;
        let tililix = steps
            .iter()
            .any(|step| matches!(step.program, StackProgram::Tililix(_)));
        let shape = if tililix {
            Shape::Tililix {
                cursor_steps: slots_with(steps, TililixFunction::Cursor).len(),
            }
        } else {
            Shape::Ghostty {
                passes: steps.len(),
            }
        };
        // Every target covers the whole pane, header strip included.
        self.stack
            .ensure_targets(gl, params.size_px, shape, stats)?;
        if tililix {
            self.stack.prepare_slots(gl, steps, shader.now_us, stats)?;
        }
        fonts.begin_frame();
        let metrics = fonts.metrics(grid);
        let palette = FramePalette::new(snapshot.colors(), snapshot.modes().reverse_video, params);
        let (uniforms, globals) = self.advance_uniforms(frame, &palette, &metrics);
        let (mut paint, drawn) = if tililix {
            self.draw_tililix(
                gl, fonts, frame, &palette, metrics, &uniforms, &globals, stats,
            )?
        } else {
            // A Ghostty-only stack moves no letters: the move targets go.
            self.moves.hide(gl);
            let paint =
                self.paint_pictures(gl, fonts, frame, &palette, metrics, false, None, stats)?;
            let drawn = self
                .stack
                .run_ghostty(gl, steps, &globals, self.stack.diagnose())?;
            (paint, drawn)
        };
        stats.shader_passes = drawn.user_passes;
        paint.draw_calls += self.paint_preedit_over(gl, frame, &metrics, drawn.last)?;
        let present = self
            .pool
            .texture(target)
            .ok_or_else(|| StackError::from(GlError::Other("frame targets missing".into())))?;
        paint.draw_calls += drawn.draw_calls + stack::composite(gl, present, drawn.last)?;
        gl.timer_end();
        stats.gpu_time_ns = gpu_time_ns;
        gl.check_error()?;
        let fence = gl.raw().fence()?;
        Ok((FenceHandle::from_raw(fence), paint))
    }

    /// A stack frame with a Tililix step, in its order: the cell grid synced (cell ages
    /// included), `TililixPane` packed from the pane's inputs, this frame's facts and the
    /// typed list, `Globals` and `TililixPane` written once, the move targets made, the
    /// buffers, the letter shifts, the pictures painted with the shift, the warps over them,
    /// the moved-cursor fix-up, then the layer phases. Returns the pictures' paint counters
    /// and the stack's draws (shift and warp passes count as shader passes, the fix-up only as
    /// draw calls).
    #[allow(clippy::too_many_arguments)]
    fn draw_tililix(
        &mut self,
        gl: &Gl,
        fonts: &mut FontSystem,
        frame: &StackFrame<'_>,
        palette: &FramePalette,
        metrics: CellMetrics,
        uniforms: &ShaderUniforms,
        globals: &[u8; STD140_SIZE],
        stats: &mut FrameStats,
    ) -> Result<(PaintStats, Drawn), StackError> {
        let StackFrame {
            snapshot,
            shader,
            steps,
            ..
        } = *frame;
        let pane_px = self.stack.size_px();
        let diagnose = self.stack.diagnose();
        let base = premultiplied_linear(palette.clear());
        let mut facts = self.frame_facts(frame, uniforms, &metrics, pane_px);
        let grid = self.sync_grid(gl, frame, palette, stats)?;
        facts.typed = self.cell_grid.typed_cells();
        let pane = pane_block(&shader.inputs, &facts, shader.now_us);
        let inputs = TililixInputs {
            globals,
            pane: &pane,
            base,
            opacity: base[3],
            grid,
        };
        let (globals_buffer, pane_buffer) = self.stack.upload_tililix(gl, &inputs)?;
        let letters = slots_with(steps, TililixFunction::MoveLetter);
        let warps = slots_with(steps, TililixFunction::Warp);
        let move_frame = MoveFrame {
            pane_px,
            letters: &letters,
            warps: &warps,
            uniforms,
            snapshot,
            globals: globals_buffer,
            pane: pane_buffer,
            diagnose,
        };
        self.moves.begin(gl, &move_frame, stats)?;
        let buffers = self.stack.run_buffers(gl, steps, &inputs, diagnose)?;
        let bound_grid = self.stack.grid_texture(inputs.grid)?;
        let (shift, shift_passes) = {
            let stack = &self.stack;
            let mut bind = |slot: SlotId, function: TililixFunction, size: (u32, u32)| {
                stack.bind_step(gl, steps, bound_grid, slot, function, size)
            };
            self.moves.shift(gl, &move_frame, &mut bind)?
        };
        let paint = self.paint_pictures(gl, fonts, frame, palette, metrics, true, shift, stats)?;
        let painted = self.stack.pictures()?;
        let (pictures, warp_passes) = {
            let stack = &self.stack;
            let mut bind = |slot: SlotId, function: TililixFunction, size: (u32, u32)| {
                stack.bind_step(gl, steps, bound_grid, slot, function, size)
            };
            self.moves.warp(gl, &move_frame, &mut bind, painted)?
        };
        let fixups = self.moves.finish(gl, &move_frame)?;
        let programs = gl.stack_programs()?;
        let layers = self
            .stack
            .run_tililix(gl, steps, &inputs, pictures, programs, diagnose)?;
        let moved = shift_passes + warp_passes;
        Ok((
            paint,
            Drawn {
                last: layers.last,
                draw_calls: buffers.draw_calls + moved + fixups + layers.draw_calls,
                user_passes: buffers.user_passes + moved + layers.user_passes,
            },
        ))
    }

    /// Uploads the cell grid's changed rows when a step of the frame's stack reads it (its
    /// layout says `uses_grid`), keeping cell ages exactly while a step's layout says
    /// `uses_age`; the grid's texture then. None otherwise, the grid and its ages freed (the
    /// stack binds a blank one).
    fn sync_grid(
        &mut self,
        gl: &Gl,
        frame: &StackFrame<'_>,
        palette: &FramePalette,
        stats: &mut FrameStats,
    ) -> Result<Option<glow::NativeTexture>, GlError> {
        let StackFrame {
            snapshot,
            shader,
            steps,
            highlights,
            ..
        } = *frame;
        let any_step = |wants: fn(&TililixLayout) -> bool| {
            steps.iter().any(|step| {
                matches!(&step.program, StackProgram::Tililix(program) if wants(program.layout()))
            })
        };
        if !any_step(|layout| layout.uses_grid) {
            // Kept only while read: a stack that stops reading it frees it at once.
            std::mem::take(&mut self.cell_grid).delete(gl);
            return Ok(None);
        }
        let ages = any_step(|layout| layout.uses_age);
        self.cell_grid
            .set_age(ages.then(|| grid::age_clock(shader.now_us, &shader.age)));
        let view = GridView::new(palette);
        stats.grid_upload_bytes += self.cell_grid.sync(gl, snapshot, &view, highlights)?;
        Ok(self.cell_grid.texture())
    }

    /// What the renderer knows of this frame for `TililixPane`: grid and cell size, when the
    /// pane (`pane_px`) and the cell size last changed, the cursor's real cell and quad,
    /// scrolling, Ghostty's time step, and the cell area below the header strip.
    fn frame_facts(
        &mut self,
        frame: &StackFrame<'_>,
        uniforms: &ShaderUniforms,
        metrics: &CellMetrics,
        pane_px: (u32, u32),
    ) -> FrameFacts {
        let StackFrame {
            snapshot,
            params,
            shader,
            ..
        } = *frame;
        let (rows, cols) = (snapshot.rows(), snapshot.cols());
        let cell_px = (metrics.width, metrics.height);
        let (scroll_offset, scrollback_rows) = stack::scroll_rows(snapshot.viewport());
        FrameFacts {
            grid_size: (idx(cols), idx(rows)),
            cell_px,
            size_changed_us: self.stack.observe_area(pane_px, shader.now_us),
            cell_changed_us: self.stack.observe_cell(cell_px, shader.now_us),
            cursor_cell: snapshot
                .cursor()
                .filter(|c| c.row < rows && c.col < cols)
                .map(|c| (idx(c.col), idx(c.row))),
            cursor_quad: uniforms.current_cursor,
            cursor_drawn: cursor_quad(snapshot, params, metrics).is_some(),
            scroll_offset,
            scrollback_rows,
            time_delta: uniforms.time_delta,
            cell_area: cell_area(pane_px, params.top_inset_px),
            typed: TypedCells::default(),
        }
    }

    /// Paints the pictures a stack frame starts from: Ghostty-only, the scene (base clear,
    /// every layer but the preedit, the cursor); with a Tililix step, the text picture (every
    /// layer but the preedit and the cursor, on transparent; scheme-coloured cells leave the
    /// pond clear) and the cursor picture (the cursor alone, on transparent). Glyphs move by `shift` (None: in place).
    /// Reused while the frame key without the shader half and the stack's kind are unchanged
    /// and no step has `moveLetter` or `warp`; repainted every frame otherwise. Pictures painted
    /// with a shift are never reused.
    #[allow(clippy::too_many_arguments)]
    fn paint_pictures(
        &mut self,
        gl: &Gl,
        fonts: &mut FontSystem,
        frame: &StackFrame<'_>,
        palette: &FramePalette,
        metrics: CellMetrics,
        tililix: bool,
        shift: Option<glow::NativeTexture>,
        stats: &mut FrameStats,
    ) -> Result<PaintStats, RenderError> {
        let StackFrame {
            grid,
            snapshot,
            params,
            steps,
            highlights,
            ..
        } = *frame;
        let key = |fonts: &FontSystem| {
            let epoch = fonts.epoch(grid);
            FrameKey::unshaded(snapshot, params, highlights, epoch, grid.id(), metrics)
        };
        stats.rows_in_frame = idx(snapshot.rows());
        if !moving(steps) && self.stack.pictures_hold(key(fonts), tililix) {
            return Ok(PaintStats::default());
        }
        let inputs = Inputs {
            grid,
            snapshot,
            params,
            pond: tililix,
            highlights,
        };
        let ranges = self.prepare(gl, fonts, &inputs, palette, stats)?;
        let uniforms = FrameUniforms {
            viewport_px: self.stack.size_px(),
            grid_origin_px: grid_origin(params),
            cell_px: (metrics.width, metrics.height),
            grid: grid.id(),
        };
        let missing = || RenderError::from(GlError::Other("shader pictures missing".into()));
        let scene = self.stack.scene().ok_or_else(missing)?;
        let clear = if tililix {
            TRANSPARENT
        } else {
            palette.clear()
        };
        let mut painter = Painter::begin(gl, scene, &uniforms, clear)?;
        painter.set_shift(shift);
        if tililix {
            self.paint_text(&mut painter, &ranges, snapshot, uniforms.cell_px);
        } else {
            // The preedit is UI: `paint_preedit_over` draws it over the passes' output.
            self.paint_text(&mut painter, &ranges, snapshot, uniforms.cell_px);
            if let Some(glyphs) = self.glyph_buf.as_ref() {
                draw_range(&mut painter, glyphs, &ranges.cursor);
            }
        }
        let mut paint = painter.end_offscreen()?;
        if tililix {
            let cursor = self.stack.cursor_picture().ok_or_else(missing)?;
            let mut painter = Painter::begin(gl, cursor, &uniforms, TRANSPARENT)?;
            painter.set_shift(shift);
            if let Some(glyphs) = self.glyph_buf.as_ref() {
                draw_range(&mut painter, glyphs, &ranges.cursor);
            }
            paint.draw_calls += painter.end_offscreen()?.draw_calls;
        }
        if shift.is_none() {
            // Rasterising may have reset the atlas: key the pictures with the epoch drawn at.
            self.stack.set_pictures_key(key(fonts), tililix);
        } else {
            // Shifted letters are this frame's alone: the key does not say so, and a frame
            // whose stack lost its last `moveLetter` must repaint them in place.
            self.stack.forget_pictures();
        }
        Ok(paint)
    }

    /// Draws the preedit overlay of the last prepared frame over `last`, the stack's final
    /// picture, so no pass, letter move or cursor effect touches it; the draw calls (none
    /// without a preedit). Reused pictures share the frame key, hence the overlay, of the
    /// frame that prepared it.
    fn paint_preedit_over(
        &self,
        gl: &Gl,
        frame: &StackFrame<'_>,
        metrics: &CellMetrics,
        last: glow::NativeTexture,
    ) -> Result<u32, GlError> {
        let Some(glyphs) = self.glyph_buf.as_ref().filter(|_| !self.preedit.is_empty()) else {
            return Ok(0);
        };
        let picture = self
            .stack
            .picture_target(last)
            .ok_or_else(|| GlError::Other("stack picture missing".into()))?;
        let uniforms = FrameUniforms {
            viewport_px: self.stack.size_px(),
            grid_origin_px: grid_origin(frame.params),
            cell_px: (metrics.width, metrics.height),
            grid: frame.grid.id(),
        };
        let mut painter = Painter::resume(gl, picture, &uniforms)?;
        draw_range(&mut painter, glyphs, &self.preedit);
        Ok(painter.end_offscreen()?.draw_calls)
    }

    /// The unshaded frame, leaving the stack state as it is (`render` frees it first).
    fn render_plain(
        &mut self,
        gl: &Gl,
        fonts: &mut FontSystem,
        grid: &GridHandle,
        snapshot: &Snapshot,
        params: &FrameParams,
    ) -> Result<RenderedFrame, RenderError> {
        if params.size_px.0 == 0 || params.size_px.1 == 0 {
            return Err(RenderError::ZeroSize);
        }
        let mut stats = FrameStats {
            frames_built: 1,
            ..FrameStats::default()
        };
        self.size_px = Some(params.size_px);
        let target = self
            .pool
            .acquire(gl, params.size_px, self.mode, &mut stats)?;
        self.ensure_scene(gl, params.size_px, &mut stats)?;

        fonts.begin_frame();
        let metrics = fonts.metrics(grid);
        let palette = FramePalette::new(snapshot.colors(), snapshot.modes().reverse_video, params);
        let highlights = search::sorted_runs(snapshot);
        let inputs = Inputs {
            grid,
            snapshot,
            params,
            pond: false,
            highlights: &highlights,
        };
        let ranges = self.prepare(gl, fonts, &inputs, &palette, &mut stats)?;
        let uniforms = FrameUniforms {
            viewport_px: params.size_px,
            grid_origin_px: grid_origin(params),
            cell_px: (metrics.width, metrics.height),
            grid: grid.id(),
        };
        let gpu_time_ns = gl.timer_begin();
        let (fence, paint) =
            self.paint(gl, &uniforms, palette.clear(), &ranges, target, snapshot)?;
        gl.timer_end();
        stats.gpu_time_ns = gpu_time_ns;
        self.pool.hold(target);
        // Drawn: the pane is visible again. A frame that failed above leaves it hidden.
        self.hidden = None;
        self.close_stats(fonts, &mut stats, paint);
        Ok(RenderedFrame {
            texture: target,
            size_px: params.size_px,
            fence,
            stats,
            mode: self.mode,
            births: CauseSet::default(),
        })
    }

    /// Advances Ghostty's uniform history for this frame (mouse and date from the pane's
    /// inputs, resolution the whole pane); the uniforms and their std140 block.
    fn advance_uniforms(
        &mut self,
        frame: &StackFrame<'_>,
        palette: &FramePalette,
        metrics: &CellMetrics,
    ) -> (ShaderUniforms, [u8; STD140_SIZE]) {
        let StackFrame {
            snapshot,
            params,
            shader,
            ..
        } = *frame;
        let generation = snapshot.generation();
        let cursor = snapshot.cursor();
        let inputs = UniformInputs {
            frame_time: shader.frame_time,
            pane_px: params.size_px,
            top_inset_px: params.top_inset_px,
            cursor_drawn: cursor_quad(snapshot, params, metrics),
            cursor_rgba: palette.cursor(),
            requested_shape: cursor.map_or(CursorShape::Block, |c| c.shape),
            cursor_visible: cursor.is_some_and(|c| c.visible),
            snapshot_changed: self.uniform_generation != Some(generation),
            focused: params.focused,
            colors: snapshot.colors(),
            selection: params.selection_color,
            mouse: shader.inputs.mouse.shadertoy,
            date: shader.inputs.date,
        };
        let uniforms = self.uniforms.advance(&inputs);
        self.uniform_generation = Some(generation);
        let block = uniforms.to_std140();
        (uniforms, block)
    }
}

impl Default for Renderer {
    fn default() -> Self {
        Self::new()
    }
}

impl FrameRenderer for Renderer {
    fn render(
        &mut self,
        gl: &Gl,
        fonts: &mut FontSystem,
        grid: &GridHandle,
        snapshot: &Snapshot,
        params: &FrameParams,
    ) -> Result<RenderedFrame, RenderError> {
        if params.size_px.0 == 0 || params.size_px.1 == 0 {
            return Err(RenderError::ZeroSize);
        }
        // The unshaded path: a pane that left its stack frees its targets, slots, move targets
        // and cell grid, and the failure counts start over.
        self.stack.leave(gl);
        self.moves.hide(gl);
        std::mem::take(&mut self.cell_grid).delete(gl);
        self.render_plain(gl, fonts, grid, snapshot, params)
    }

    fn reclaim(&mut self, gl: &Gl, target: TargetId, fence: FenceHandle) {
        if self.pool.take_lost(target) {
            // Its sync object died with the lost context; dropping the handle is all that is left.
            return;
        }
        gl.delete_fence(fence);
        let (size, hidden, mode) = (self.size_px, self.hidden, self.mode);
        let keep = |t: &PresentTexture| {
            Some(t.size_px()) == size
                && t.mode() == mode
                && hidden.is_none_or(|kept| kept == Some(t.id()))
        };
        if !self.pool.release(gl, target, keep) {
            log::debug!("released texture {target:?} is not in this pane's pool");
        }
    }

    fn hide(&mut self, gl: &Gl, keep: Option<TargetId>) {
        self.hidden = Some(keep);
        if let Some(scene) = self.scene.take() {
            scene.delete(gl);
        }
        self.stack.hide(gl);
        self.moves.hide(gl);
        self.pool.delete_free(gl, keep);
        if let Some(buf) = self.bg_buf.take() {
            buf.delete(gl);
        }
        if let Some(buf) = self.glyph_buf.take() {
            buf.delete(gl);
        }
        self.images.clear(gl);
        std::mem::take(&mut self.cell_grid).delete(gl);
        self.forget_rows();
    }

    fn context_lost(&mut self) {
        // The objects died with the context: drop the handles, never call GL on them.
        self.scene = None;
        self.stack.forget();
        self.moves.context_lost();
        self.bg_buf = None;
        self.glyph_buf = None;
        self.pool.forget();
        self.images.forget();
        self.cell_grid.forget();
        self.forget_rows();
    }

    fn destroy(&mut self, gl: &Gl) -> Vec<PresentTexture> {
        self.hide(gl, None);
        self.stack.leave(gl);
        self.pool.take_all()
    }

    fn set_present_mode(&mut self, mode: PresentMode) {
        self.mode = mode;
    }

    /// Unshaded when `params.shader` is None, `stack` is empty or the context cannot build the
    /// composite program (a cached failure, never retried in a frame). A cell area with no
    /// height draws unshaded too, but keeps the stack's slots as a hidden pane does. With a
    /// Tililix step and stack programs that failed to build, `GlError::StackFailed` at once.
    /// Failing frames are counted per slot when a step is to blame, else for the whole stack;
    /// at `SHADER_FAILURE_LIMIT` they return `GlError::ShaderFailed` or `GlError::StackFailed`.
    /// A lost context never counts; a success, another stack or an unshaded frame starts the
    /// counts over.
    fn render_shaded(
        &mut self,
        gl: &Gl,
        fonts: &mut FontSystem,
        grid: &GridHandle,
        snapshot: &Snapshot,
        params: &FrameParams,
        stack: &[StackStep],
    ) -> Result<RenderedFrame, RenderError> {
        let shader = match params.shader.as_ref() {
            Some(shader) if !stack.is_empty() && params.size_px.0 > 0 => shader,
            _ => return self.render(gl, fonts, grid, snapshot, params),
        };
        if params.size_px.1 <= params.top_inset_px {
            // No cell area to shade: the header alone, drawn unshaded, while the stack keeps
            // its slots (small buffers, counters, load times) for the next frame with one.
            self.stack.hide(gl);
            self.moves.hide(gl);
            return self.render_plain(gl, fonts, grid, snapshot, params);
        }
        let tililix = stack
            .iter()
            .any(|step| matches!(step.program, StackProgram::Tililix(_)));
        if tililix {
            if let Err(err) = gl.stack_programs() {
                // No Tililix step can ever run on this context: stop the stack, once, rather
                // than draw unshaded under a running-shader icon every frame.
                return Err(RenderError::Gl(GlError::StackFailed(err.to_string())));
            }
        }
        if gl.composite_program().is_err() {
            return self.render(gl, fonts, grid, snapshot, params);
        }
        let highlights = search::sorted_runs(snapshot);
        let frame = StackFrame {
            grid,
            snapshot,
            params,
            shader,
            steps: stack,
            highlights: &highlights,
        };
        match self.render_stack(gl, fonts, &frame) {
            Ok(rendered) => {
                self.stack.succeeded(shader.now_us);
                Ok(rendered)
            }
            Err(err) => Err(self.stack.conclude(err)),
        }
    }

    fn memory(&self) -> PaneMemory {
        let scene = self.scene.as_ref().map_or(0, SceneTarget::bytes);
        let rows = self.rows.iter().map(RowState::bytes).sum::<u64>()
            + (self.rows.capacity() * std::mem::size_of::<RowState>()) as u64;
        PaneMemory {
            textures: self.pool.count()
                + u32::from(self.scene.is_some())
                + u32::from(self.cell_grid.texture().is_some())
                + self.stack.textures()
                + self.moves.textures(),
            texture_bytes: self.pool.bytes()
                + scene
                + self.cell_grid.bytes()
                + self.stack.texture_bytes()
                + self.moves.texture_bytes(),
            row_state_bytes: rows + self.scratch.bytes(),
            instance_bytes: self.bg_buf.as_ref().map_or(0, InstanceBuffer::bytes)
                + self.glyph_buf.as_ref().map_or(0, InstanceBuffer::bytes)
                + self.stack.buffer_bytes()
                + self.moves.buffer_bytes(),
            image_texture_bytes: self.images.bytes(),
        }
    }
}

impl From<moves::StepError> for StackError {
    fn from(error: moves::StepError) -> Self {
        match error.slot {
            Some(slot) => Self::Step {
                slot,
                error: error.error,
            },
            None => Self::from(error.error),
        }
    }
}

/// Uploads `items` into `buf`, creating it on first use; bytes uploaded.
fn upload<T: Instance>(
    gl: &Gl,
    buf: &mut Option<InstanceBuffer<T>>,
    items: &[T],
) -> Result<u64, GlError> {
    if buf.is_none() {
        *buf = Some(InstanceBuffer::new(gl)?);
    }
    let Some(buf) = buf.as_mut() else {
        return Ok(0);
    };
    buf.upload(gl, items)
}

/// One glyph draw call over `range`, none when it is empty.
fn draw_range(painter: &mut Painter<'_>, buf: &InstanceBuffer<GlyphInstance>, range: &Range<u32>) {
    if !range.is_empty() {
        painter.glyphs(buf, range.clone());
    }
}

/// Device px of cell (0, 0)'s top-left in the pane: below the header strip.
fn grid_origin(params: &FrameParams) -> (i32, i32) {
    (0, i32::try_from(params.top_inset_px).unwrap_or(i32::MAX))
}

/// `TililixPane.tililixCellArea`: the pane below its `top_inset_px` strip as (x, y, w, h),
/// device px, y up from the pane's bottom-left (the strip is at the top, so y is 0).
fn cell_area(pane_px: (u32, u32), top_inset_px: u32) -> [f32; 4] {
    let height = pane_px.1.saturating_sub(top_inset_px);
    [0.0, 0.0, pane_px.0 as f32, height as f32]
}

/// The cursor rectangle this frame draws, device px from the grid's top-left, y down; None
/// when no cursor is drawn (hidden, blinked off, outside the grid).
fn cursor_quad(snapshot: &Snapshot, params: &FrameParams, m: &CellMetrics) -> Option<CursorQuad> {
    if !params.cursor_visible {
        return None;
    }
    let c = snapshot
        .cursor()
        .filter(|c| c.row < snapshot.rows() && c.col < snapshot.cols())?;
    let span = rows::span(snapshot.screen().cell(c.row, c.col));
    Some(overlay::cursor_quad(
        params.cursor_style,
        (c.row, c.col, span),
        m,
        params.scale,
    ))
}

/// Some step moves letters or warps: the pictures change every frame.
fn moving(steps: &[StackStep]) -> bool {
    steps.iter().any(|step| {
        matches!(&step.program, StackProgram::Tililix(program)
            if program.layout().functions.has(TililixFunction::MoveLetter)
                || program.layout().functions.has(TililixFunction::Warp))
    })
}

/// Slots of the steps defining `function`, in list order.
fn slots_with(steps: &[StackStep], function: TililixFunction) -> Vec<SlotId> {
    steps
        .iter()
        .filter(|step| {
            matches!(&step.program, StackProgram::Tililix(program)
                if program.layout().functions.has(function))
        })
        .map(|step| step.slot)
        .collect()
}

/// Empties `cells` and hands its allocation over under another lifetime, so the shaping
/// input buffer outlives the snapshot its cells borrowed (in-place collect keeps the buffer).
// `filter` cannot change the lifetime; `filter_map` to None can, and still collects in place.
#[allow(clippy::unnecessary_filter_map)]
fn recycle<'a, 'b>(cells: Vec<CellInput<'a>>) -> Vec<CellInput<'b>> {
    cells.into_iter().filter_map(|_| None).collect()
}

/// Saturating `usize` to `u32`.
fn idx(n: usize) -> u32 {
    u32::try_from(n).unwrap_or(u32::MAX)
}

/// Opacity below which unfocused text is drawn as blocks instead of glyphs.
const REDACT_THRESHOLD: f32 = 0.2;
/// Failing shader frames in a row after which the chain is reported failed.
pub const SHADER_FAILURE_LIMIT: u32 = 3;

/// Desaturates toward WCAG luminance gray, then lowers alpha; returns (rgb, alpha, redacted)
/// where redacted = opacity < 0.2 (draw a block, not text). Channels are straight sRGB in 0..=1.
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

/// In device px (the engine's placement pixels are device px): destination relative to the
/// grid origin, source in texels, both cropped to the `grid_px` rectangle. Fixed and relative
/// entries come at full size and may start above or left of the grid; uncropped, they would
/// paint over the pane header the surface also covers. None when a cell size or a
/// destination/source extent is zero (Ghostty skips those) or nothing of the
/// entry lies on the grid. Products are f64 and may round for extreme inputs; every result is
/// clamped, so the output is finite, inside the grid and inside the entry's source rectangle.
pub fn placement_geometry(
    entry: ResolvedPlacement,
    cell_px: (u32, u32),
    grid_px: (u32, u32),
) -> Option<ImageInstance> {
    let extents = [
        cell_px.0,
        cell_px.1,
        entry.dest_w,
        entry.dest_h,
        entry.source.w,
        entry.source.h,
    ];
    if extents.contains(&0) {
        return None;
    }
    let (cw, ch) = (f64::from(cell_px.0), f64::from(cell_px.1));
    let x = crop_axis(
        f64::from(entry.view_col) * cw + f64::from(entry.offset_x),
        f64::from(entry.dest_w),
        f64::from(entry.source.x),
        f64::from(entry.source.w),
        f64::from(grid_px.0),
    )?;
    let y = crop_axis(
        f64::from(entry.view_row) * ch + f64::from(entry.offset_y),
        f64::from(entry.dest_h),
        f64::from(entry.source.y),
        f64::from(entry.source.h),
        f64::from(grid_px.1),
    )?;
    Some(ImageInstance {
        dest: [
            x.dest as f32,
            y.dest as f32,
            x.dest_len as f32,
            y.dest_len as f32,
        ],
        src: [
            x.src as f32,
            y.src as f32,
            x.src_len as f32,
            y.src_len as f32,
        ],
    })
}

/// One axis of a placement cropped to `0..limit`.
struct Span {
    dest: f64,
    dest_len: f64,
    src: f64,
    src_len: f64,
}

/// Crops the destination `dest..dest + dest_len` to `0..limit` and the source by the same
/// fraction, so the visible part keeps its scale; None when nothing is left.
fn crop_axis(dest: f64, dest_len: f64, src: f64, src_len: f64, limit: f64) -> Option<Span> {
    let start = dest.max(0.0);
    let end = (dest + dest_len).min(limit);
    if end <= start {
        return None;
    }
    let texels_per_px = src_len / dest_len;
    let src_end = src + src_len;
    // Clamped to the source rectangle: rounding at huge magnitudes must not read outside it.
    let src_start = (src + (start - dest) * texels_per_px).clamp(src, src_end);
    let src_stop = (src_start + (end - start) * texels_per_px).min(src_end);
    Some(Span {
        dest: start,
        dest_len: end - start,
        src: src_start,
        src_len: (src_stop - src_start).max(0.0),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::UnfocusedEffects;
    use proptest::prelude::*;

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

    use tililix_engine::graphics::display::geometry::Src;
    use tililix_engine::graphics::placement::{ImageId, PlacementKey};
    use tililix_engine::graphics::resolve::Kind;

    /// A grid large enough that nothing in the older cases is cropped.
    const BIG: (u32, u32) = (1000, 1000);

    /// A 4x2-pixel image placed at cell (2, 1), drawn at 8x4 px.
    fn info() -> ResolvedPlacement {
        ResolvedPlacement {
            key: PlacementKey::first(ImageId::MIN),
            kind: Kind::Fixed,
            layer: Layer::AboveText,
            z: 0,
            view_row: 1,
            view_col: 2,
            cols: 1,
            rows: 1,
            offset_x: 0,
            offset_y: 0,
            source: Src {
                x: 0,
                y: 0,
                w: 4,
                h: 2,
            },
            dest_w: 8,
            dest_h: 4,
        }
    }

    #[test]
    fn geometry_scales_source_to_placement_pixel_size() {
        let g = placement_geometry(info(), (10, 20), BIG).expect("drawable placement");
        assert_eq!(g.dest, [20.0, 20.0, 8.0, 4.0]);
        assert_eq!(g.src, [0.0, 0.0, 4.0, 2.0]);
    }

    #[test]
    fn geometry_ignores_grid_size() {
        let i = ResolvedPlacement {
            cols: 0,
            rows: 0,
            ..info()
        };
        assert!(placement_geometry(i, (10, 20), BIG).is_some());
    }

    #[test]
    fn geometry_rejects_zero_destination() {
        for (w, h) in [(0, 4), (8, 0), (0, 0)] {
            let i = ResolvedPlacement {
                dest_w: w,
                dest_h: h,
                ..info()
            };
            assert_eq!(placement_geometry(i, (10, 20), BIG), None, "dest {w}x{h}");
        }
    }

    #[test]
    fn geometry_rejects_zero_source() {
        for (w, h) in [(0, 2), (4, 0)] {
            let i = ResolvedPlacement {
                source: Src {
                    w,
                    h,
                    ..info().source
                },
                ..info()
            };
            assert_eq!(placement_geometry(i, (10, 20), BIG), None, "source {w}x{h}");
        }
    }

    #[test]
    fn geometry_rejects_zero_cell_size() {
        assert_eq!(placement_geometry(info(), (0, 20), BIG), None);
        assert_eq!(placement_geometry(info(), (10, 0), BIG), None);
    }

    #[test]
    fn geometry_keeps_offsets() {
        let i = ResolvedPlacement {
            view_col: 1,
            offset_x: 3,
            offset_y: 2,
            source: Src {
                x: 1,
                ..info().source
            },
            ..info()
        };
        let g = placement_geometry(i, (10, 20), BIG).expect("drawable placement");
        assert_eq!((g.dest[0], g.dest[1]), (13.0, 22.0));
        assert_eq!(g.src[0], 1.0);
    }

    /// A 50x70 image drawn 1:1 at cell (0, 0) on a 10x5 grid of 11x24 cells.
    fn tall() -> ResolvedPlacement {
        ResolvedPlacement {
            view_col: 0,
            view_row: 0,
            dest_w: 50,
            dest_h: 70,
            source: Src {
                w: 50,
                h: 70,
                ..info().source
            },
            ..info()
        }
    }

    const CELL: (u32, u32) = (11, 24);
    const GRID: (u32, u32) = (110, 120);

    #[test]
    fn geometry_crops_rows_scrolled_above_the_grid() {
        let i = ResolvedPlacement {
            view_row: -1,
            ..tall()
        };
        let g = placement_geometry(i, CELL, GRID).expect("partly visible");
        assert_eq!(g.dest, [0.0, 0.0, 50.0, 46.0]);
        assert_eq!(g.src, [0.0, 24.0, 50.0, 46.0]);
    }

    #[test]
    fn a_placement_cropped_by_source_keeps_its_destination() {
        let i = ResolvedPlacement {
            source: Src {
                x: 1,
                y: 0,
                w: 2,
                h: 2,
            },
            ..info()
        };
        let g = placement_geometry(i, (10, 20), BIG).expect("drawable placement");
        assert_eq!(g.dest, [20.0, 20.0, 8.0, 4.0], "the box is the placement's");
        assert_eq!(g.src, [1.0, 0.0, 2.0, 2.0], "only the source window moves");
    }

    #[test]
    fn negative_view_rows_clip_at_the_top() {
        let i = ResolvedPlacement {
            view_row: -2,
            ..tall()
        };
        let g = placement_geometry(i, CELL, GRID).expect("partly visible");
        assert_eq!(g.dest, [0.0, 0.0, 50.0, 22.0]);
        assert_eq!(g.src, [0.0, 48.0, 50.0, 22.0]);
    }

    #[test]
    fn geometry_crops_right_and_bottom_overflow() {
        let i = ResolvedPlacement {
            view_col: 8,
            view_row: 4,
            ..tall()
        };
        let g = placement_geometry(i, CELL, GRID).expect("partly visible");
        assert_eq!(g.dest, [88.0, 96.0, 22.0, 24.0]);
        assert_eq!(g.src, [0.0, 0.0, 22.0, 24.0]);
    }

    #[test]
    fn geometry_crops_the_source_in_proportion_when_scaled() {
        // 50x70 texels drawn at 100x140 px, one row (24 px) scrolled off: 12 texels go.
        let i = ResolvedPlacement {
            view_row: -1,
            dest_w: 100,
            dest_h: 140,
            ..tall()
        };
        let g = placement_geometry(i, CELL, GRID).expect("partly visible");
        assert_eq!(g.dest, [0.0, 0.0, 100.0, 116.0]);
        assert_eq!(g.src, [0.0, 12.0, 50.0, 58.0]);
    }

    #[test]
    fn geometry_drops_placements_outside_the_grid() {
        for (col, row) in [(0, -3), (10, 0), (0, 5), (-5, 0)] {
            let i = ResolvedPlacement {
                view_col: col,
                view_row: row,
                ..tall()
            };
            assert_eq!(placement_geometry(i, CELL, GRID), None, "at ({col}, {row})");
        }
    }

    #[test]
    fn recycled_shaping_input_keeps_its_allocation() {
        let mut v: Vec<CellInput<'static>> = Vec::with_capacity(300);
        v.push(CellInput {
            c: 'a',
            extra: None,
            kind: crate::font::shape::CellKind::Narrow,
            style: crate::types::FontStyle::Regular,
            fg: [255; 4],
            is_cursor: false,
        });
        let back: Vec<CellInput<'_>> = recycle(v);
        assert!(back.is_empty());
        assert!(back.capacity() >= 300, "capacity {}", back.capacity());
    }

    #[test]
    fn scratch_counts_the_ink_marks() {
        let mut s = Scratch::default();
        s.inked.reserve_exact(64);
        assert!(s.bytes() >= 64, "{}", s.bytes());
    }

    /// Entries built from extreme but valid-looking values: positions anywhere in `i32`,
    /// offsets, sizes and cells anywhere in `u32`, a source rectangle inside an image.
    fn extreme_entry(
        (col, row): (i32, i32),
        (ox, oy): (u32, u32),
        (pw, ph): (u32, u32),
        (sx, sy, sw, sh): (u32, u32, u32, u32),
    ) -> ResolvedPlacement {
        ResolvedPlacement {
            view_col: col,
            view_row: row,
            offset_x: ox,
            offset_y: oy,
            dest_w: pw,
            dest_h: ph,
            source: Src {
                x: sx,
                y: sy,
                w: sw,
                h: sh,
            },
            ..info()
        }
    }

    proptest! {
        /// Finite, positive, inside the grid, source inside the image (the image is as large
        /// as the source rectangle's far corner).
        #[test]
        fn geometry_is_finite_inside_the_grid_and_inside_the_image(
            pos in (any::<i32>(), any::<i32>()),
            off in (any::<u32>(), any::<u32>()),
            size in (any::<u32>(), any::<u32>()),
            cell in (any::<u32>(), any::<u32>()),
            grid in (0u32..=1 << 24, 0u32..=1 << 24),
            src in (0u32..1 << 24, 0u32..1 << 24, 1u32..=1 << 24, 1u32..=1 << 24),
        ) {
            let e = extreme_entry(pos, off, size, src);
            let (image_w, image_h) = (f64::from(src.0) + f64::from(src.2), f64::from(src.1) + f64::from(src.3));
            if let Some(g) = placement_geometry(e, cell, grid) {
                prop_assert!(g.dest.iter().chain(g.src.iter()).all(|v| v.is_finite()));
                let d = g.dest.map(f64::from);
                let s = g.src.map(f64::from);
                prop_assert!(d[2] > 0.0 && d[3] > 0.0, "positive size {d:?}");
                prop_assert!(d[0] >= 0.0 && d[1] >= 0.0);
                prop_assert!(d[0] + d[2] <= f64::from(grid.0) + 2.0, "inside the grid width");
                prop_assert!(d[1] + d[3] <= f64::from(grid.1) + 2.0, "inside the grid height");
                let slack_x = image_w * 1e-6 + 1e-3;
                let slack_y = image_h * 1e-6 + 1e-3;
                prop_assert!(s[0] >= f64::from(src.0) - slack_x && s[0] + s[2] <= image_w + slack_x);
                prop_assert!(s[1] >= f64::from(src.1) - slack_y && s[1] + s[3] <= image_h + slack_y);
                prop_assert!(s[2] >= 0.0 && s[3] >= 0.0);
            }
        }

        /// Whatever the grid (up to `u32::MAX`): finite, non-negative origin, positive size.
        #[test]
        fn geometry_survives_a_grid_of_any_size(
            pos in (any::<i32>(), any::<i32>()),
            off in (any::<u32>(), any::<u32>()),
            size in (any::<u32>(), any::<u32>()),
            cell in (any::<u32>(), any::<u32>()),
            grid in (any::<u32>(), any::<u32>()),
            src in (any::<u32>(), any::<u32>(), any::<u32>(), any::<u32>()),
        ) {
            if let Some(g) = placement_geometry(extreme_entry(pos, off, size, src), cell, grid) {
                prop_assert!(g.dest.iter().chain(g.src.iter()).all(|v| v.is_finite()));
                prop_assert!(g.dest[0] >= 0.0 && g.dest[1] >= 0.0);
                prop_assert!(g.dest[2] > 0.0 && g.dest[3] > 0.0);
            }
        }
    }

    #[test]
    fn geometry_extremes_do_not_panic() {
        for col in [i32::MIN, -1, 0, i32::MAX] {
            for cell in [(1, 1), (u32::MAX, u32::MAX)] {
                let e = extreme_entry(
                    (col, col),
                    (u32::MAX, u32::MAX),
                    (u32::MAX, u32::MAX),
                    (0, 0, u32::MAX, u32::MAX),
                );
                let _ = placement_geometry(e, cell, (u32::MAX, u32::MAX));
            }
        }
    }
}
