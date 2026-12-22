//! Pins the renderer's public signatures: every caller codes against them, so a change here
//! is a change for every caller. Each test only coerces items to their declared types.

#![allow(clippy::type_complexity)] // the pinned types are the point

#[test]
fn sprite_signatures() {
    use tililix_render::font::sprite;
    use tililix_render::types::{CellMetrics, GlyphBitmap};

    let _: fn(char) -> bool = sprite::is_sprite;
    let _: fn(char, &CellMetrics, u8) -> Option<GlyphBitmap> = sprite::rasterize_sprite;
    let _: fn(char, f64, f64) -> Option<(f64, f64, f64, f64)> = sprite::block_element_rect;
}

#[test]
fn types_signatures() {
    use std::time::Duration;

    use tililix_render::clock::thread_cpu_time;
    use tililix_render::compat::CellFlags;
    use tililix_render::compat::Snapshot;
    use tililix_render::types::{
        AtlasFormat, AtlasRect, AtlasView, CauseSet, CellMetrics, CursorStyle, FaceStyle,
        FeatureInfo, FeatureSetId, FeatureSetting, FenceHandle, FontError, FontId,
        FontRenderOptions, FontSpec, FontStats, FontStyle, FrameKey, FrameParams, FrameStats,
        GlError, GlyphBitmap, GlyphEntry, GlyphFlags, GlyphKey, GridId, HintStyle, PaneMemory,
        PresentMode, RenderError, RenderedFrame, SearchColors, SrgbAlpha, TargetId,
        UnfocusedEffects,
    };

    let _: fn() -> Duration = thread_cpu_time;
    let _: fn(bool, bool) -> FontStyle = FontStyle::from_attrs;
    let _: fn(&pango::Context) -> FontRenderOptions = FontRenderOptions::from_context;
    let _: fn(&str, f64, f64, f64, FontRenderOptions) -> FontSpec = FontSpec::new;
    let _: fn(&CellMetrics, f64) -> (f64, f64) = CellMetrics::logical;
    let _: fn(&CellMetrics, (u32, u32), u32) -> (usize, usize) = CellMetrics::grid_size;
    let _: fn(&CellMetrics, usize, usize, u32) -> (u32, u32) = CellMetrics::min_size_px;
    let _: fn(AtlasFormat) -> usize = AtlasFormat::bytes_per_pixel;
    let _: fn(&FrameParams) -> u64 = FrameParams::key_hash;
    let _: fn(&Snapshot, &FrameParams, u32, GridId, CellMetrics) -> FrameKey = FrameKey::new;
    let _: fn(usize) -> FenceHandle = FenceHandle::from_raw;
    let _: fn(&FenceHandle) -> usize = FenceHandle::raw;
    let _: fn(&mut FrameStats, &FrameStats) = FrameStats::add;

    let _: (FontId, FeatureSetId, GridId) = (FontId::SPRITE, FeatureSetId::DEFAULT, GridId(0));
    let _ = [
        FontStyle::Regular,
        FontStyle::Bold,
        FontStyle::Italic,
        FontStyle::BoldItalic,
    ];
    let _ = FaceStyle {
        weight: 400,
        italic: false,
    };
    let _ = [
        HintStyle::Default,
        HintStyle::None,
        HintStyle::Slight,
        HintStyle::Medium,
        HintStyle::Full,
    ];
    let _ = FontRenderOptions {
        hint_style: HintStyle::Default,
    };
    let _ = FontSpec {
        family: String::new(),
        styles: [FaceStyle {
            weight: 400,
            italic: false,
        }; 4],
        size_px: 1.0,
        scale: 1.0,
        options: FontRenderOptions::default(),
    };
    let _: [GlyphFlags; 3] = [GlyphFlags::COLOR, GlyphFlags::WIDE, GlyphFlags::FIT];
    let _ = GlyphKey {
        font: FontId(0),
        glyph: 0,
        flags: GlyphFlags::empty(),
        constraint: 0,
    };
    let _ = FeatureSetting {
        tag: *b"ss01",
        on: true,
    };
    let _ = FeatureInfo {
        tag: *b"ss01",
        name: String::new(),
        preview: String::new(),
        changes: Vec::new(),
        aliases: Vec::new(),
    };
    let _ = CellMetrics {
        width: 1,
        height: 1,
        baseline: 1,
        underline_position: 1,
        underline_thickness: 1,
        strikethrough_position: 1,
        strikethrough_thickness: 1,
    };
    let _ = AtlasView {
        format: AtlasFormat::R8,
        side: 0,
        pixels: &[],
        dirty: &[],
        epoch: 0,
        modified: 0,
    };
    let _ = AtlasRect {
        x: 0,
        y: 0,
        w: 0,
        h: 0,
    };
    let _ = GlyphEntry {
        rect: AtlasRect::default(),
        left: 0,
        top: 0,
        format: AtlasFormat::Rgba8,
    };
    let _ = GlyphBitmap {
        format: AtlasFormat::R8,
        width: 0,
        height: 0,
        left: 0,
        top: 0,
        pixels: Vec::new(),
    };
    let _ = [
        CursorStyle::Block,
        CursorStyle::Bar,
        CursorStyle::Underline,
        CursorStyle::Hollow,
    ];
    let colour = SrgbAlpha {
        rgb: [0; 3],
        alpha: 1.0,
    };
    let _ = FrameParams {
        size_px: (1, 1),
        scale: 1.0,
        top_inset_px: 0,
        focused: true,
        cursor_visible: true,
        cursor_style: CursorStyle::Block,
        selection_color: colour,
        hovered_url: Vec::new(),
        unfocused: UnfocusedEffects {
            transparency: 0.0,
            desaturation: 0.0,
        },
        background: colour,
        ligatures: true,
        feature_set: FeatureSetId::DEFAULT,
        preedit: None,
        search_colors: SearchColors::default(),
        shader: None,
    };
    let _ = RenderedFrame {
        texture: TargetId {
            gl_name: 0,
            slot: 0,
        },
        size_px: (0, 0),
        fence: FenceHandle::from_raw(0),
        stats: FrameStats::default(),
        mode: PresentMode::FinalPass,
        births: CauseSet::default(),
    };
    let _ = [PresentMode::FinalPass, PresentMode::Direct];
    let _: PresentMode = PresentMode::default();
    let _ = PaneMemory {
        textures: 0,
        texture_bytes: 0,
        row_state_bytes: 0,
        instance_bytes: 0,
        image_texture_bytes: 0,
    };
    let _ = FontStats {
        glyphs_rasterized: 0,
        atlas_growths: 0,
        atlas_resets: 0,
        shape_hits: 0,
        shape_misses: 0,
    };
    let _: [GlError; 10] = [
        GlError::Load(String::new()),
        GlError::MissingSymbol(String::new()),
        GlError::Version {
            found: String::new(),
        },
        GlError::Shader(String::new()),
        GlError::Framebuffer(0),
        GlError::Code(0),
        GlError::ContextLost,
        GlError::Other(String::new()),
        GlError::ShaderFailed {
            slot: tililix_render::types::SlotId(0),
            message: String::new(),
        },
        GlError::StackFailed(String::new()),
    ];
    let _: [FontError; 3] = [
        FontError::NoFont(String::new()),
        FontError::Size(0.0),
        FontError::Unavailable("x"),
    ];
    let _: [RenderError; 4] = [
        RenderError::Gl(GlError::ContextLost),
        RenderError::Font(FontError::Size(0.0)),
        RenderError::PoolExhausted,
        RenderError::ZeroSize,
    ];
    let _: [CellFlags; 3] = [
        CellFlags::FG_IS_DEFAULT_FG,
        CellFlags::FG_IS_DEFAULT_BG,
        CellFlags::BG_IS_DEFAULT_FG,
    ];
}

#[test]
fn shaping_and_feature_signatures() {
    use tililix_render::font::features::{self, FeatureRegistry, FeatureSet};
    use tililix_render::font::fonts::{FaceSet, FontTable};
    use tililix_render::font::shape::{self, CellInput, CellKind, ShapeStats, ShapedGlyph, Shaper};
    use tililix_render::types::{
        FeatureInfo, FeatureSetId, FeatureSetting, FontId, FontStyle, GlyphFlags, GlyphKey,
    };

    let _: bool = shape::BREAK_AT_BLANKS;
    let _: usize = shape::RUN_CACHE_CAPACITY;
    let _: usize = shape::RUN_CACHE_BYTES;
    let _ = [CellKind::Narrow, CellKind::Wide, CellKind::Spacer];
    let _ = CellInput {
        c: 'a',
        extra: None,
        kind: CellKind::Narrow,
        style: FontStyle::Regular,
        fg: [0; 4],
        is_cursor: false,
    };
    let key = GlyphKey {
        font: FontId(0),
        glyph: 0,
        flags: GlyphFlags::empty(),
        constraint: 0,
    };
    let _ = ShapedGlyph {
        cell: 0,
        key,
        dx: 0,
        dy: 0,
    };
    let _ = ShapeStats { hits: 0, misses: 0 };
    let _: fn() -> Shaper = Shaper::new;
    let _: fn() -> Shaper = Shaper::default;
    let _: fn(&mut Shaper, bool) = Shaper::set_break_at_blanks;
    let _: fn(
        &mut Shaper,
        &pango::Context,
        &mut FontTable,
        &FaceSet,
        &FeatureSet,
        &[CellInput<'_>],
        &mut Vec<ShapedGlyph>,
    ) = Shaper::shape_row;
    let _: fn(&mut Shaper) -> ShapeStats = Shaper::take_stats;

    let _: usize = features::MAX_USER_FEATURES;
    let _: [[u8; 4]; 3] = features::LIGATURE_TAGS;
    let _: fn([u8; 4]) -> bool = features::offered;
    let _: fn([u8; 4]) -> bool = features::valid_tag;
    let _: fn(&[FeatureSetting], bool, &[[u8; 4]]) -> String = features::feature_string;
    let _: fn(&FeatureSet) -> FeatureSetId = FeatureSet::id;
    let _: fn(&FeatureSet) -> &str = FeatureSet::pango_features;
    let _: fn() -> FeatureRegistry = FeatureRegistry::new;
    let _: fn() -> FeatureRegistry = FeatureRegistry::default;
    let _: fn(&mut FeatureRegistry, &[FeatureSetting], bool, &[[u8; 4]]) -> FeatureSetId =
        FeatureRegistry::intern;
    let _: for<'a> fn(&'a FeatureRegistry, FeatureSetId) -> &'a FeatureSet = FeatureRegistry::get;
    let _: fn(&pango::Font) -> Vec<[u8; 4]> = features::font_feature_tags;
    let _: fn(&pango::Context, &str) -> Vec<FeatureInfo> = features::available_features;
}
#[test]
fn font_owner_signatures() {
    use tililix_render::font::atlas::{ATLAS_START_SIDE, R8_CAP, RGBA_CAP};
    use tililix_render::font::fonts::{FaceSet, FontTable};
    use tililix_render::font::raster;
    use tililix_render::font::registry::GridHandle;
    use tililix_render::font::shape::{CellInput, ShapedGlyph};
    use tililix_render::font::system::FontSystem;
    use tililix_render::types::{
        AtlasFormat, AtlasView, CellMetrics, FeatureSetId, FeatureSetting, FontError, FontId,
        FontRenderOptions, FontSpec, FontStats, FontStyle, GlyphBitmap, GlyphEntry, GlyphKey,
        GridId,
    };

    let _: fn() -> FontTable = FontTable::new;
    let _: fn() -> FontTable = FontTable::default;
    let _: fn(&mut FontTable, &pango::Font, f64, f64, FontRenderOptions) -> FontId =
        FontTable::intern;
    let _: for<'a> fn(&'a FontTable, FontId) -> Option<&'a pango::Font> = FontTable::font;
    let _: fn(&FontTable) -> usize = FontTable::len;
    let _: fn(&FontTable) -> bool = FontTable::is_empty;
    let _: fn(&FontSpec) -> FaceSet = FaceSet::new;
    let _: for<'a> fn(&'a FaceSet, FontStyle) -> &'a pango::FontDescription = FaceSet::description;
    let _: fn(&FaceSet) -> &FontSpec = FaceSet::spec;
    let _: fn(&mut FaceSet, &str) = FaceSet::set_shaping_family;
    let _: for<'a> fn(&'a FaceSet, FontStyle) -> &'a pango::FontDescription =
        FaceSet::shaping_description;

    let _: fn(&pango::Context, &FontSpec) -> Result<CellMetrics, FontError> = CellMetrics::measure;
    let _: fn(&pango::Font, GlyphKey, &CellMetrics, u32) -> Option<GlyphBitmap> = raster::rasterize;
    let _: [u32; 3] = [ATLAS_START_SIDE, R8_CAP, RGBA_CAP];
    let _: fn(&GridHandle) -> GridId = GridHandle::id;

    let _: fn() -> FontSystem = FontSystem::new;
    let _: fn() -> FontSystem = FontSystem::default;
    let _: fn(&mut FontSystem, u32) = FontSystem::set_max_texture_size;
    let _: fn(&mut FontSystem, &FontSpec) -> Result<GridHandle, FontError> = FontSystem::acquire;
    let _: fn(&FontSystem, &GridHandle) -> CellMetrics = FontSystem::metrics;
    let _: fn(&mut FontSystem, &GridHandle, &[FeatureSetting], bool) -> FeatureSetId =
        FontSystem::intern_features;
    let _: fn(&mut FontSystem) = FontSystem::begin_frame;
    let _: fn(&mut FontSystem, &GridHandle, FeatureSetId, &[CellInput<'_>], &mut Vec<ShapedGlyph>) =
        FontSystem::shape_row;
    let _: fn(&mut FontSystem, &GridHandle, GlyphKey) -> Option<GlyphEntry> = FontSystem::glyph;
    let _: fn(&FontSystem, &GridHandle) -> u32 = FontSystem::epoch;
    let _: for<'a> fn(&'a FontSystem, &GridHandle, AtlasFormat) -> AtlasView<'a> =
        FontSystem::atlas;
    let _: fn(&mut FontSystem, &GridHandle, AtlasFormat) = FontSystem::mark_synced;
    let _: fn(&FontSystem, &GridHandle) -> (u64, u64) = FontSystem::atlas_memory;
    let _: fn(&mut FontSystem, bool) = FontSystem::set_break_at_blanks;
    let _: fn(&mut FontSystem) -> FontStats = FontSystem::take_stats;
    let _: fn(&mut FontSystem) -> Vec<GridId> = FontSystem::take_dropped;
}
#[test]
fn gl_signatures() {
    use std::ffi::c_void;
    use std::ops::Range;

    use tililix_render::gl::buffers::{Instance, InstanceBuffer};
    use tililix_render::gl::instances::{glyph_flags, BgInstance, GlyphInstance, ImageInstance};
    use tililix_render::gl::paint::{FrameUniforms, PaintStats, Painter};
    use tililix_render::gl::targets::{PresentTexture, SceneTarget};
    use tililix_render::gl::textures::ImageTexture;
    use tililix_render::gl::{self, Gl, GlApi, GlCaps, ResetStatus};
    use tililix_render::shader::dialect::ShaderExtensions;
    use tililix_render::types::{
        AtlasView, FenceHandle, GlError, GridId, PresentMode, SrgbAlpha, TargetId,
    };

    fn instance<T: Instance>() {}
    instance::<BgInstance>();
    instance::<GlyphInstance>();
    instance::<ImageInstance>();
    let _: [u8; 3] = [
        glyph_flags::COLOR_ATLAS,
        glyph_flags::SOLID,
        glyph_flags::STATIC,
    ];
    let _ = GlyphInstance {
        bg: [0; 4],
        cell: [0u16; 2],
        ..GlyphInstance::default()
    };

    let _ = [GlApi::Gl33Core, GlApi::Gles30];
    let _ = [ResetStatus::Ok, ResetStatus::Lost];
    let _ = GlCaps {
        api: GlApi::Gles30,
        version: (3, 0),
        max_texture_size: 4096,
        timer_query: false,
        reset_status: false,
        vendor: String::new(),
        renderer: String::new(),
        shader_extensions: ShaderExtensions::default(),
        float_targets: false,
        float32_linear: false,
    };
    let _: fn(&GlCaps) -> bool = GlCaps::is_software;
    let _: fn(GlApi) -> Result<Gl, GlError> = Gl::load;
    let _: fn(GlApi, &mut dyn FnMut(&str) -> *const c_void) -> Result<Gl, GlError> = Gl::load_with;
    let _: fn(&Gl) -> &GlCaps = Gl::caps;
    let _: fn(&Gl) -> Result<(), GlError> = Gl::check_error;
    let _: fn(&Gl) -> ResetStatus = Gl::reset_status;
    let _: fn(&Gl, GridId, &AtlasView<'_>) -> Result<u64, GlError> = Gl::sync_atlas;
    let _: fn(&Gl, GridId) = Gl::drop_atlas;
    let _: fn(&Gl, FenceHandle) = Gl::delete_fence;
    let _: fn(GlApi) -> &'static str = gl::shader_prefix;

    let _: fn(&Gl, (u32, u32)) -> Result<SceneTarget, GlError> = SceneTarget::new;
    let _: fn(&SceneTarget) -> (u32, u32) = SceneTarget::size_px;
    let _: fn(&SceneTarget) -> u64 = SceneTarget::bytes;
    let _: fn(SceneTarget, &Gl) = SceneTarget::delete;
    let _: fn(&Gl, (u32, u32), u8) -> Result<PresentTexture, GlError> = PresentTexture::new;
    let _: fn(&Gl, (u32, u32), u8, PresentMode) -> Result<PresentTexture, GlError> =
        PresentTexture::with_mode;
    let _: fn(&PresentTexture) -> PresentMode = PresentTexture::mode;
    let _: fn(&PresentTexture) -> TargetId = PresentTexture::id;
    let _: fn(&PresentTexture) -> (u32, u32) = PresentTexture::size_px;
    let _: fn(&PresentTexture) -> u64 = PresentTexture::bytes;
    let _: fn(PresentTexture, &Gl) = PresentTexture::delete;

    let _: fn(&Gl) -> Result<InstanceBuffer<BgInstance>, GlError> =
        InstanceBuffer::<BgInstance>::new;
    let _: fn(&mut InstanceBuffer<BgInstance>, &Gl, &[BgInstance]) -> Result<u64, GlError> =
        InstanceBuffer::<BgInstance>::upload;
    let _: fn(&InstanceBuffer<BgInstance>) -> u32 = InstanceBuffer::<BgInstance>::len;
    let _: fn(&InstanceBuffer<BgInstance>) -> bool = InstanceBuffer::<BgInstance>::is_empty;
    let _: fn(&InstanceBuffer<BgInstance>) -> u64 = InstanceBuffer::<BgInstance>::bytes;
    let _: fn(InstanceBuffer<BgInstance>, &Gl) = InstanceBuffer::<BgInstance>::delete;

    let _: fn(&Gl, u32, u32, &[u8]) -> Result<ImageTexture, GlError> = ImageTexture::upload;
    let _: fn(&ImageTexture) -> u64 = ImageTexture::bytes;
    let _: fn(ImageTexture, &Gl) = ImageTexture::delete;
    let _: fn(&mut ImageTexture, &Gl, u32, u32, &[u8]) -> Result<(), GlError> =
        ImageTexture::update;

    let _ = FrameUniforms {
        viewport_px: (1, 1),
        grid_origin_px: (0, 0),
        cell_px: (1, 1),
        grid: GridId(0),
    };
    let _ = PaintStats { draw_calls: 0 };

    /// The impl's `'g` is early-bound, so the painter methods are pinned at one `'g`.
    #[allow(clippy::extra_unused_lifetimes)] // `'g` is the point: it pins one lifetime
    fn painter<'g>() {
        let _: fn(&'g Gl, &SceneTarget, &FrameUniforms, SrgbAlpha) -> Result<Painter<'g>, GlError> =
            Painter::begin;
        let _: fn(
            &'g Gl,
            &PresentTexture,
            &FrameUniforms,
            SrgbAlpha,
        ) -> Result<Painter<'g>, GlError> = Painter::begin_direct;
        let _: fn(&mut Painter<'g>, &InstanceBuffer<BgInstance>) = Painter::backgrounds;
        let _: fn(&mut Painter<'g>, &InstanceBuffer<GlyphInstance>, Range<u32>) = Painter::glyphs;
        let _: fn(&mut Painter<'g>, &ImageTexture, &ImageInstance) = Painter::image;
        let _: fn(Painter<'g>, &PresentTexture) -> Result<(FenceHandle, PaintStats), GlError> =
            Painter::finish;
    }
    painter();
}
#[test]
fn frame_signatures() {
    use tililix_engine::graphics::resolve::ResolvedPlacement as Resolved;
    use tililix_render::compat::Snapshot;
    use tililix_render::font::registry::GridHandle;
    use tililix_render::font::system::FontSystem;
    use tililix_render::frame::{
        self, FrameParams, FrameRenderer, FrameStats, RenderError, RenderedFrame, Renderer,
    };
    use tililix_render::gl::instances::ImageInstance;
    use tililix_render::gl::targets::PresentTexture;
    use tililix_render::gl::Gl;
    use tililix_render::types::{FenceHandle, PaneMemory, PresentMode, TargetId, UnfocusedEffects};

    let _: fn() -> Renderer = Renderer::new;
    let _: fn() -> Renderer = Renderer::default;
    let _: fn(
        &mut Renderer,
        &Gl,
        &mut FontSystem,
        &GridHandle,
        &Snapshot,
        &FrameParams,
    ) -> Result<RenderedFrame, RenderError> = <Renderer as FrameRenderer>::render;
    let _: fn(&mut Renderer, &Gl, TargetId, FenceHandle) = <Renderer as FrameRenderer>::reclaim;
    let _: fn(&mut Renderer, &Gl, Option<TargetId>) = <Renderer as FrameRenderer>::hide;
    let _: fn(&mut Renderer) = <Renderer as FrameRenderer>::context_lost;
    let _: fn(&mut Renderer, &Gl) -> Vec<PresentTexture> = <Renderer as FrameRenderer>::destroy;
    let _: fn(&Renderer) -> PaneMemory = <Renderer as FrameRenderer>::memory;
    let _: fn(&mut Renderer, PresentMode) = <Renderer as FrameRenderer>::set_present_mode;
    let _: fn([f32; 3], f32, UnfocusedEffects) -> ([f32; 3], f32, bool) =
        frame::apply_unfocused_effects;
    let _: fn(Resolved, (u32, u32), (u32, u32)) -> Option<ImageInstance> =
        frame::placement_geometry;
    let _: Option<FrameStats> = None;
}

#[cfg(feature = "test-egl")]
#[test]
fn testing_signatures() {
    use tililix_render::gl::{Gl, GlApi};
    use tililix_render::testing::{self, Driver, EglHarness};
    use tililix_render::types::{GlError, TargetId};

    let _ = [Driver::Software, Driver::Default];
    let _: fn(GlApi, Driver) -> Result<EglHarness, GlError> = EglHarness::new;
    let _: fn(&EglHarness) -> &Gl = EglHarness::gl;
    let _: fn(&EglHarness, TargetId, (u32, u32)) -> Result<Vec<u8>, GlError> =
        EglHarness::read_rgba;
    let _: fn() -> [GlApi; 2] = testing::apis_under_test;
}

/// Compiles only for `!Send` types: for a `Send` type both impls apply and inference fails.
trait AmbiguousIfSend<A> {
    fn some_item() {}
}
impl<T: ?Sized> AmbiguousIfSend<()> for T {}
impl<T: ?Sized + Send> AmbiguousIfSend<u8> for T {}

#[test]
fn owner_thread_types_are_not_send() {
    use tililix_render::font::registry::GridHandle;
    use tililix_render::font::system::FontSystem;
    use tililix_render::frame::Renderer;
    use tililix_render::gl::targets::{PresentTexture, SceneTarget};
    use tililix_render::gl::Gl;

    let _ = <FontSystem as AmbiguousIfSend<_>>::some_item;
    let _ = <GridHandle as AmbiguousIfSend<_>>::some_item;
    let _ = <Gl as AmbiguousIfSend<_>>::some_item;
    let _ = <Renderer as AmbiguousIfSend<_>>::some_item;
    let _ = <SceneTarget as AmbiguousIfSend<_>>::some_item;
    let _ = <PresentTexture as AmbiguousIfSend<_>>::some_item;
}

/// Neutral stubs reached at run time return empty values instead of panicking.
#[test]
fn neutral_renderer_neither_panics_nor_holds_memory() {
    use tililix_render::frame::{self, FrameRenderer, Renderer};
    use tililix_render::types::{PaneMemory, UnfocusedEffects};

    let mut renderer = Renderer::default();
    renderer.context_lost();
    assert_eq!(renderer.memory(), PaneMemory::default());
    let fx = UnfocusedEffects::default();
    let _ = frame::apply_unfocused_effects([0.5; 3], 1.0, fx);
}

#[test]
fn shader_signatures() {
    use std::sync::Arc;
    use std::time::Duration;

    use tililix_engine::engine::Colours;
    use tililix_render::compat::CursorShape;
    use tililix_render::gl::GlApi;
    use tililix_render::shader::dialect::{self, ShaderDialect, ShaderExtensions};
    use tililix_render::shader::source::{self, ShaderSource, SourceError};
    use tililix_render::shader::uniforms::{
        self, CursorQuad, ShaderUniforms, UniformInputs, UniformState, STD140_MEMBERS, STD140_SIZE,
    };
    use tililix_render::types::SrgbAlpha;

    fn send_sync<T: Send + Sync>() {}
    send_sync::<ShaderSource>();
    send_sync::<Arc<ShaderSource>>();

    let _: (usize, &str) = (source::MAX_SOURCE_BYTES, source::RESERVED_PREFIX);
    let _: fn(Vec<u8>) -> Result<ShaderSource, SourceError> = source::validate;
    let _: fn(&ShaderSource) -> &str = ShaderSource::text;
    let _: fn(&ShaderSource) -> [u8; 32] = ShaderSource::sha256;
    let _: fn(&ShaderSource) -> bool = ShaderSource::defines_normalize;
    let _ = [
        SourceError::TooLarge,
        SourceError::NotUtf8 { line: 1 },
        SourceError::Nul { line: 1 },
        SourceError::Empty,
        SourceError::VersionDirective { line: 1 },
        SourceError::ExtensionDirective { line: 1 },
        SourceError::Reserved {
            line: 1,
            ident: String::new(),
        },
    ];

    let _: fn(GlApi, (u32, u32), &ShaderExtensions) -> ShaderDialect = dialect::select_dialect;
    let _: fn(ShaderDialect, &ShaderSource) -> String = dialect::assemble_fragment;
    let _: fn(ShaderDialect) -> String = dialect::pass_vertex;
    let _: fn(&str, &str) -> Vec<String> = dialect::map_info_log;
    let _ = [
        ShaderDialect::Glsl430Core,
        ShaderDialect::Glsl330Core { pack420: true },
        ShaderDialect::Essl31 {
            version: (3, 1),
            implicit_conversions: true,
        },
        ShaderDialect::Essl30,
    ];
    let _ = ShaderExtensions {
        pack420: false,
        implicit_conversions: false,
        parallel_compile: false,
    };

    let _: usize = STD140_SIZE;
    let _: [(&str, usize); 27] = STD140_MEMBERS;
    let _: fn(&ShaderUniforms) -> [u8; STD140_SIZE] = ShaderUniforms::to_std140;
    let _: fn() -> ShaderUniforms = ShaderUniforms::default;
    let _: fn(CursorQuad, u32) -> [f32; 4] = uniforms::cursor_uniform;
    let _: fn() -> UniformState = UniformState::new;
    let _: fn(&mut UniformState, &UniformInputs<'_>) -> ShaderUniforms = UniformState::advance;
    fn _inputs(colors: &Colours) -> UniformInputs<'_> {
        UniformInputs {
            frame_time: Duration::ZERO,
            pane_px: (0, 0),
            top_inset_px: 0,
            cursor_drawn: Some(CursorQuad {
                left: 0,
                top: 0,
                width: 0,
                height: 0,
            }),
            cursor_rgba: [0; 4],
            requested_shape: CursorShape::Block,
            cursor_visible: true,
            snapshot_changed: true,
            focused: true,
            colors,
            selection: SrgbAlpha {
                rgb: [0; 3],
                alpha: 1.0,
            },
            mouse: [0.0; 4],
            date: [0.0; 4],
        }
    }
}

#[test]
fn shader_gl_signatures() {
    use std::sync::Arc;
    use std::time::Duration;

    use tililix_render::compat::Snapshot;
    use tililix_render::font::registry::GridHandle;
    use tililix_render::font::system::FontSystem;
    use tililix_render::frame::{FrameRenderer, Renderer};
    use tililix_render::gl::{Gl, GlCaps};
    use tililix_render::shader::dialect::ShaderExtensions;
    use tililix_render::shader::inputs::PaneInputs;
    use tililix_render::shader::library::{
        FailureKind, PassProgram, ShaderFailure, ShaderId, ShaderLibrary, ShaderStatus,
        StackProgram, TililixProgram,
    };
    use tililix_render::shader::source::ShaderSource;
    use tililix_render::shader::tililix::TililixLayout;
    use tililix_render::types::{
        AgeInputs, FrameParams, FrameStats, GlError, RenderError, RenderedFrame, ShaderFrame,
        SlotId, StackEntry, StackStep,
    };

    let _: fn(&GlCaps) -> ShaderLibrary = ShaderLibrary::new;
    let _: fn(&mut ShaderLibrary, &Gl, &Arc<ShaderSource>) -> ShaderId = ShaderLibrary::request;
    let _: fn(&mut ShaderLibrary, &Gl, ShaderId) = ShaderLibrary::release;
    let _: fn(&mut ShaderLibrary, &Gl) -> Vec<(ShaderId, ShaderStatus)> = ShaderLibrary::poll;
    let _: fn(&ShaderLibrary, ShaderId) -> ShaderStatus = ShaderLibrary::status;
    let _: fn(&ShaderLibrary, ShaderId) -> Option<StackProgram> = ShaderLibrary::program;
    let _: fn(&ShaderLibrary) -> bool = ShaderLibrary::is_compiling;
    let _: fn(&mut ShaderLibrary) = ShaderLibrary::context_lost;
    #[cfg(feature = "test-egl")]
    let _: fn(&mut ShaderLibrary, ShaderId, bool) = ShaderLibrary::hold_compiling;
    #[cfg(feature = "test-egl")]
    let _: fn(&ShaderLibrary) -> usize = ShaderLibrary::live_programs;
    let _: fn(&ShaderLibrary) -> usize = ShaderLibrary::live_images;
    let _: fn(&TililixProgram) -> &TililixLayout = TililixProgram::layout;
    let _ = [
        FailureKind::Compile,
        FailureKind::NeedsFloatBuffers,
        FailureKind::Composite,
    ];
    let _ = [
        ShaderStatus::Compiling,
        ShaderStatus::Ready,
        ShaderStatus::Failed(ShaderFailure {
            kind: FailureKind::Compile,
            log: Vec::new(),
        }),
    ];
    let _ = |pass: PassProgram| StackProgram::Ghostty(pass);
    let _ = |program: TililixProgram| StackProgram::Tililix(program);
    let _: fn(
        &mut Renderer,
        &Gl,
        &mut FontSystem,
        &GridHandle,
        &Snapshot,
        &FrameParams,
        &[StackStep],
    ) -> Result<RenderedFrame, RenderError> = <Renderer as FrameRenderer>::render_shaded;
    /// Pins every `ShaderFrame`, `StackEntry` and `StackStep` field by name and type.
    fn frame(shader: ShaderId, program: StackProgram) -> (ShaderFrame, StackStep) {
        let slot = SlotId(0);
        (
            ShaderFrame {
                stack: vec![StackEntry { slot, shader }],
                anim_seq: 0,
                frame_time: Duration::ZERO,
                now_us: 0,
                inputs: PaneInputs::default(),
                age: AgeInputs::default(),
            },
            StackStep { slot, program },
        )
    }
    let _ = frame;
    let _ = |slot: SlotId| {
        [
            GlError::ShaderFailed {
                slot,
                message: String::new(),
            },
            GlError::StackFailed(String::new()),
        ]
    };
    let _: u32 = FrameStats::default().shader_passes;
    let _ = ShaderExtensions {
        pack420: false,
        implicit_conversions: false,
        parallel_compile: false,
    };
}

#[test]
fn shader_library_is_not_send() {
    use tililix_render::shader::library::ShaderLibrary;
    let _ = <ShaderLibrary as AmbiguousIfSend<_>>::some_item;
}

#[test]
fn tililix_shader_signatures() {
    use tililix_render::shader::dialect::ShaderDialect;
    use tililix_render::shader::inputs::{
        self, Click, DirectoryRoute, DirectoryWorld, FrameFacts, MouseInputs, OutputRate,
        PaneInputs, PaneLayout, TextTrack, TypedCells, DIRECTORY_NAMES, TILILIX_CLOCK_PERIOD_US,
        TILILIX_PANE_MEMBERS, TILILIX_PANE_SIZE, TILILIX_SHADER_MEMBERS, TILILIX_SHADER_SIZE,
        TIME_STEP_CAP_S, TYPED_CELLS,
    };
    use tililix_render::shader::source::{ShaderSource, SourceError};
    use tililix_render::shader::tililix::{
        self, BufferPrecision, BufferSize, BufferSpec, CellAgeSpec, ImageFormat, ShaderImage,
        TililixFunction, TililixFunctions, TililixLayout, MAX_BUFFER_SIDE, MAX_IMAGES,
        MAX_IMAGE_SIDE, TILILIX_PANE_BINDING, TILILIX_SHADER_BINDING,
    };

    fn send_static<T: Send + 'static>() {}
    send_static::<PaneInputs>();
    send_static::<FrameFacts>();

    let _: fn(&ShaderSource) -> Option<&TililixLayout> = ShaderSource::tililix;
    let _: fn(&ShaderSource) -> &[ShaderImage] = ShaderSource::images;
    let _: fn(&ShaderImage) -> &str = ShaderImage::name;
    let _: fn(&ShaderImage) -> (u32, u32) = ShaderImage::size;
    let _: fn(&ShaderImage) -> ImageFormat = ShaderImage::format;
    let _: fn(&ShaderImage) -> &[u8] = ShaderImage::texels;
    let _: fn(ImageFormat) -> usize = ImageFormat::bytes_per_texel;
    let _: (u32, usize) = (MAX_IMAGE_SIDE, MAX_IMAGES);
    let _: fn(ShaderDialect, &ShaderSource, TililixFunction) -> String = tililix::assemble_tililix;
    let _: fn(TililixFunctions, TililixFunction) -> bool = TililixFunctions::has;
    let _: Vec<TililixFunction> = TililixFunctions::default().iter().collect();
    let _ = [
        TililixFunction::BufferA,
        TililixFunction::BufferB,
        TililixFunction::BufferC,
        TililixFunction::BufferD,
        TililixFunction::MoveLetter,
        TililixFunction::Warp,
        TililixFunction::Background,
        TililixFunction::Cursor,
        TililixFunction::Front,
    ];
    let _ = TililixLayout {
        functions: TililixFunctions::default(),
        buffers: [
            Some(BufferSpec {
                size: BufferSize::Fixed {
                    width: 1,
                    height: 1,
                },
                precision: BufferPrecision::Full,
            }),
            Some(BufferSpec {
                size: BufferSize::Pane,
                precision: BufferPrecision::Half,
            }),
            None,
            None,
        ],
        uses_grid: false,
        uses_age: false,
        cell_age: Some(CellAgeSpec {
            settle_ms: 1_500,
            causes: tililix_render::types::CauseSet::ALL,
        }),
    };
    let _: (u32, u32, u32) = (
        MAX_BUFFER_SIDE,
        TILILIX_PANE_BINDING,
        TILILIX_SHADER_BINDING,
    );
    let _: (i64, f32, usize, usize) = (
        TILILIX_CLOCK_PERIOD_US,
        TIME_STEP_CAP_S,
        TILILIX_PANE_SIZE,
        TILILIX_SHADER_SIZE,
    );
    let _: [(&str, usize); 43] = TILILIX_PANE_MEMBERS;
    let _: [(&str, usize); 2] = TILILIX_SHADER_MEMBERS;
    let _: [DirectoryWorld; 3] = [
        DirectoryWorld::Unknown,
        DirectoryWorld::Root,
        DirectoryWorld::Home,
    ];
    let _: [u32; DIRECTORY_NAMES] = DirectoryRoute::default().names;
    let _: fn(i64) -> f32 = inputs::wrapped_seconds;
    let _: fn(Option<i64>, i64) -> f32 = inputs::age_seconds;
    let _: fn(i64) -> u32 = inputs::cell_clock_ms;
    let _: fn(&PaneInputs, &FrameFacts, i64) -> [u8; TILILIX_PANE_SIZE] = inputs::pane_block;
    let _: fn(i64, [i32; 4], i64) -> [u8; TILILIX_SHADER_SIZE] = inputs::shader_block;
    let _ = PaneInputs {
        tab_origin_us: 0,
        key_us: None,
        output_us: None,
        output_rate: OutputRate::Normal,
        bell_us: None,
        notification_us: None,
        mouse: MouseInputs {
            shadertoy: [0.0; 4],
            buttons: 0,
            click: Some(Click {
                position: [0.0; 2],
                at_us: 0,
            }),
        },
        title: TextTrack {
            hash: 0,
            changed_us: None,
        },
        tab_name: TextTrack::default(),
        directory: TextTrack::default(),
        directory_route: DirectoryRoute {
            world: DirectoryWorld::Home,
            depth: 0,
            names: [0; DIRECTORY_NAMES],
            tail: 0,
        },
        layout: PaneLayout {
            rect: [0.0; 4],
            tab_size_px: [0.0; 2],
            edges: 0,
            neighbours: 0,
            pane_count: 1,
            pane_index: 1,
        },
        window_maximized: false,
        pane_context: [0.0; 4],
        tab_context: [0.0; 4],
        date: [0.0; 4],
    };
    let _ = FrameFacts {
        grid_size: (0, 0),
        cell_px: (0, 0),
        size_changed_us: None,
        cell_changed_us: None,
        cursor_cell: None,
        cursor_quad: [0.0; 4],
        cursor_drawn: false,
        cell_area: [0.0; 4],
        scroll_offset: 0,
        scrollback_rows: 0,
        time_delta: 0.0,
        typed: TypedCells {
            count: 0,
            cells: [[0; 3]; TYPED_CELLS],
        },
    };
    let _ = [OutputRate::Quiet, OutputRate::Flooding];
    let _ = [
        SourceError::MarkerAfterCode { line: 1 },
        SourceError::DuplicateMarker { line: 1 },
        SourceError::UnknownPragma {
            line: 1,
            word: String::new(),
        },
        SourceError::BadBuffer { line: 1 },
        SourceError::BufferTooLarge { line: 1 },
        SourceError::BufferTwice { line: 1 },
        SourceError::BadCellAge { line: 1 },
        SourceError::CellAgeTwice { line: 1 },
        SourceError::BufferWithoutFunction { line: 1, name: 'A' },
        SourceError::MainImageInTililix { line: 1 },
        SourceError::NoTililixFunction,
    ];
}

#[test]
fn grid_signatures() {
    use tililix_render::types::FrameStats;

    let _: u64 = FrameStats::default().grid_upload_bytes;
    let _: usize = tililix_render::frame::grid::GRID_TEXEL_BYTES;
}

#[cfg(feature = "test-egl")]
#[test]
fn grid_probe_signatures() {
    use tililix_render::compat::Snapshot;
    use tililix_render::frame::grid::GridProbe;
    use tililix_render::gl::Gl;
    use tililix_render::types::{FrameParams, GlError};

    let _: fn() -> GridProbe = GridProbe::new;
    let _: fn(&mut GridProbe, &Gl, &Snapshot, &FrameParams) -> Result<u64, GlError> =
        GridProbe::sync;
    let _: fn(&GridProbe, &Gl) -> Result<Vec<[u32; 4]>, GlError> = GridProbe::texels;
    let _: fn(GridProbe, &Gl) = GridProbe::delete;
}

#[test]
fn shader_stack_signatures() {
    use tililix_render::shader::stack::{
        too_large_buffer, too_large_message, OUT_OF_MEMORY_MESSAGE,
    };

    let _: &str = OUT_OF_MEMORY_MESSAGE;
    let _: fn(char) -> String = too_large_message;
    let _: fn(&str) -> Option<char> = too_large_buffer;
}

#[test]
fn age_signatures() {
    use tililix_render::compat::{Cell, Snapshot, SnapshotModes};
    use tililix_render::frame::age::{
        cell_clock_ms, cell_key, AgeClock, AgeCursor, AgeWork, CellAge, FrameAges, FramePlan,
        TypedCell, TypedList, CAUSE_BITS, CAUSE_SHIFT, CHUNK, CHUNK_NON_BLANK_MIN, KEY_GRAPHEME,
        KEY_SPACER, KEY_SPACER_HEAD, KEY_WIDE, RETIRE_MS, RUN_EQUAL_MIN, SEARCH_MIN, SPAN_MIN,
        TYPED_LIST_LEN, TYPED_PATH_MAX, TYPED_WINDOW_MS, VOTED,
    };
    use tililix_render::types::{CauseSet, CellCause};

    let _: fn(&Cell) -> u32 = cell_key;
    let _: fn(i64) -> u32 = cell_clock_ms;
    let _: fn(
        &mut CellAge,
        &[[u64; 2]],
        usize,
        usize,
        bool,
        Option<AgeCursor>,
        AgeClock,
    ) -> FramePlan = CellAge::begin;
    let _: fn(&mut CellAge, usize, &[u8], &[u32]) = CellAge::save_old_row;
    let _: fn(&mut CellAge, usize, &[u8], &[u32]) = CellAge::align_row;
    let _: fn(&mut CellAge, &mut [u8], &[u32]) = CellAge::stamp;
    let _: fn(&mut CellAge) -> FrameAges = CellAge::end;
    let _: fn(&AgeWork, usize) -> bool = AgeWork::within_bounds;
    let _: fn(&TypedList) -> &[TypedCell] = TypedList::as_slice;
    let _: fn(&TypedList) -> usize = TypedList::len;
    let _: fn(&TypedList) -> bool = TypedList::is_empty;
    let _: fn(CellCause) -> usize = CellCause::index;
    let _: fn(usize) -> Option<CellCause> = CellCause::from_index;
    let _: fn(CauseSet, CellCause) -> CauseSet = CauseSet::with;
    let _: fn(&mut CauseSet, CellCause) = CauseSet::insert;
    let _: fn(CauseSet, CellCause) -> bool = CauseSet::contains;
    let _: fn(CauseSet) -> bool = CauseSet::is_empty;
    let _: fn(CauseSet, CauseSet) -> CauseSet = CauseSet::union;
    let _: fn(&Snapshot) -> &[[u64; 2]] = Snapshot::row_ids;
    let _: [CellCause; 5] = CellCause::ALL;
    let _: (CauseSet, CauseSet) = (CauseSet::EMPTY, CauseSet::ALL);
    let _ = AgeClock {
        now_us: 0,
        typed_key_us: None,
        paste_open: false,
        viewport_moves: 0,
        scroll_delta: None,
    };
    let _ = AgeCursor {
        row: 0,
        col: 0,
        pending_wrap: false,
    };
    let _ = FramePlan {
        pack_all: false,
        rows: Vec::new(),
    };
    let _ = AgeWork {
        rewritten_cells: 0,
        copied_cells: 0,
        searched_rows: 0,
        searched_cells: 0,
        candidates: 0,
        key_compares: 0,
        chunk_hashes: 0,
        map_inserts: 0,
    };
    let _ = TypedCell {
        col: 0,
        row: 0,
        birth_ms: 0,
    };
    let _ = FrameAges {
        births: CauseSet::EMPTY,
        typed: TypedList::default(),
        work: AgeWork::default(),
    };
    let _ = SnapshotModes {
        reverse_video: false,
        mouse_tracking: false,
        alt_screen: false,
        cursor_pending_wrap: false,
    };
    let _: [usize; 6] = [
        SEARCH_MIN,
        SPAN_MIN,
        RUN_EQUAL_MIN,
        CHUNK,
        CHUNK_NON_BLANK_MIN,
        VOTED,
    ];
    let _: (i64, usize, usize) = (TYPED_WINDOW_MS, TYPED_PATH_MAX, TYPED_LIST_LEN);
    let _: [u32; 7] = [
        RETIRE_MS,
        CAUSE_SHIFT,
        CAUSE_BITS,
        KEY_WIDE,
        KEY_SPACER,
        KEY_SPACER_HEAD,
        KEY_GRAPHEME,
    ];
}

#[test]
fn symbols_signatures() {
    use tililix_render::font::symbols::{self, ICON_RANGES, SYMBOLS_FAMILY};

    let _: &'static str = SYMBOLS_FAMILY;
    let _: &'static [(char, char)] = ICON_RANGES;
    let _: fn(char) -> bool = symbols::is_nerd_icon;
    let _: fn(&str, &str) -> String = symbols::shaping_family;
}

#[test]
fn weight_signatures() {
    use tililix_render::font::weight::{style_word_weight, FaceWeights};
    use tililix_render::types::{FontSpec, MAX_WEIGHT, MIN_WEIGHT};

    let _: fn(FontSpec, u16, u16) -> FontSpec = FontSpec::with_weights;
    let _: fn(&str, Option<u16>, Option<u16>) -> FaceWeights = FaceWeights::resolve;
    let _: fn(&str) -> Option<u16> = style_word_weight;
    let _ = FaceWeights {
        normal: 400,
        bold: 700,
    };
    let _: [u16; 2] = [MIN_WEIGHT, MAX_WEIGHT];
}

#[test]
fn catalog_signatures() {
    use std::collections::HashMap;
    use std::io;
    use std::thread::JoinHandle;

    use tililix_render::font::catalog::{
        self, CatalogEntry, FontCatalog, MonospaceResults, WeightItem, WeightLabel,
    };

    let _: &str = catalog::SYSTEM_MONOSPACE;
    let _: fn(&str) -> bool = catalog::is_system_monospace;
    let _: fn() -> Vec<WeightItem> = catalog::generic_weights;
    let _: fn(&CatalogEntry, &str) -> bool = CatalogEntry::matches;
    let _: fn(&CatalogEntry, u16) -> Option<&WeightLabel> = CatalogEntry::weight_label;
    let _: fn(&WeightLabel) -> String = WeightLabel::text;
    let _: fn(&WeightLabel) -> &str = WeightLabel::english;
    let _: fn(&CatalogEntry) -> (u16, u16) = CatalogEntry::default_weights;
    let _: fn(&pango::FontMap) -> FontCatalog = FontCatalog::build;
    let _: fn(&FontCatalog) -> &[CatalogEntry] = FontCatalog::entries;
    let _: fn(&FontCatalog, &str) -> Option<usize> = FontCatalog::lookup;
    let _: fn(&FontCatalog) -> Vec<String> = FontCatalog::monospace_candidates;
    let _: fn(&mut FontCatalog, &MonospaceResults) = FontCatalog::apply_monospace;
    let _check = || -> io::Result<JoinHandle<()>> {
        catalog::spawn_monospace_check(Vec::new(), |_: MonospaceResults| {})
    };
    let _ = WeightItem {
        weight: 400,
        label: WeightLabel::Text(String::new()),
        family: None::<String>,
    };
    let _ = MonospaceResults(HashMap::<String, bool>::new());
    let _ = CatalogEntry {
        name: String::new(),
        family: String::new(),
        members: Vec::new(),
        weights: Vec::new(),
        monospace: false,
        nerd: false,
        nerd_v2: false,
        variable: false,
        draws_own_name: false,
    };
}

#[test]
fn fit_signatures() {
    use tililix_render::types::{FontId, GlyphFlags, GlyphKey};

    // FIT travels in atlas keys next to COLOR and WIDE; its bit is pinned.
    assert_eq!(GlyphFlags::FIT.bits(), 4);
    let fitted = GlyphKey {
        font: FontId(0),
        glyph: 1,
        flags: GlyphFlags::FIT,
        constraint: 7,
    };
    assert_ne!(
        fitted,
        GlyphKey {
            constraint: 8,
            ..fitted
        },
        "the constraint is part of the key"
    );
}

#[test]
fn preview_signatures() {
    use tililix_render::font::system::FontSystem;
    use tililix_render::preview::{FONT_PREVIEW_COLS, FONT_PREVIEW_ROWS, FONT_PREVIEW_SAMPLE};

    let _: &[u8] = FONT_PREVIEW_SAMPLE;
    let _: [usize; 2] = [FONT_PREVIEW_ROWS, FONT_PREVIEW_COLS];
    let _: fn(&mut FontSystem) -> Vec<tililix_render::types::GridId> = FontSystem::release_all;
}
