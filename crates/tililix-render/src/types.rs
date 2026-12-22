//! Plain data shared by the renderer's modules and its callers. Every type here is
//! `Send + 'static` (asserted at the bottom) so a render thread can own it later.

use std::hash::{Hash, Hasher};
use std::time::Duration;

use crate::compat::{SearchRun, Snapshot};
use tililix_engine::readers::view::SelectionSpan;

use crate::shader::inputs::PaneInputs;
use crate::shader::library::{ShaderId, StackProgram};

/// Interned font (face description at an absolute size, face name, size, scale);
/// stable across fontmaps.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct FontId(pub u16);

impl FontId {
    /// Procedural sprites; the glyph is the codepoint.
    pub const SPRITE: FontId = FontId(u16::MAX);
}

/// One of a spec's four faces; the discriminant indexes `FontSpec::styles`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FontStyle {
    Regular = 0,
    Bold = 1,
    Italic = 2,
    BoldItalic = 3,
}

impl FontStyle {
    /// The face a cell's bold and italic attributes select.
    pub fn from_attrs(bold: bool, italic: bool) -> Self {
        match (bold, italic) {
            (false, false) => Self::Regular,
            (true, false) => Self::Bold,
            (false, true) => Self::Italic,
            (true, true) => Self::BoldItalic,
        }
    }
}

/// Weight (100–1000, reaching Pango unrounded) and slant of one of the four variants.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct FaceStyle {
    pub weight: u16,
    pub italic: bool,
}

/// Cairo hint style of the widget's Pango context.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum HintStyle {
    #[default]
    Default,
    None,
    Slight,
    Medium,
    Full,
}

/// Hint metrics are always on, antialias always gray, subpixel order maps to gray:
/// only the hint style varies.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct FontRenderOptions {
    pub hint_style: HintStyle,
}

impl FontRenderOptions {
    /// The hint style of the context's Cairo font options; default when unset.
    pub fn from_context(ctx: &pango::Context) -> Self {
        let hint_style = match crate::ffi::context_hint_style(ctx) {
            Some(cairo::HintStyle::None) => HintStyle::None,
            Some(cairo::HintStyle::Slight) => HintStyle::Slight,
            Some(cairo::HintStyle::Medium) => HintStyle::Medium,
            Some(cairo::HintStyle::Full) => HintStyle::Full,
            _ => HintStyle::Default,
        };
        Self { hint_style }
    }
}

/// Default weight and slant of the four faces, in `FontStyle` order.
const DEFAULT_STYLES: [FaceStyle; 4] = [
    FaceStyle {
        weight: 400,
        italic: false,
    },
    FaceStyle {
        weight: 700,
        italic: false,
    },
    FaceStyle {
        weight: 400,
        italic: true,
    },
    FaceStyle {
        weight: 700,
        italic: true,
    },
];

/// Smallest and largest em size, in device px, a spec may ask for.
const MIN_SIZE_PX: f64 = 1.0;
const MAX_SIZE_PX: f64 = 512.0;

/// Plain-data font request: the same result on any thread.
#[derive(Debug, Clone, PartialEq)]
pub struct FontSpec {
    pub family: String,
    /// Indexed by `FontStyle as usize`; default (400,false),(700,false),(400,true),(700,true).
    pub styles: [FaceStyle; 4],
    /// Em size in device px: points × dpi / 72 × scale; finite and > 0.
    pub size_px: f64,
    pub scale: f64,
    pub options: FontRenderOptions,
}

impl FontSpec {
    /// `dpi` = the widget Pango context's resolution (honours desktop text scaling).
    /// Size clamped to [1, 512] px, a non-finite size is 1 px; a non-finite or
    /// non-positive scale becomes 1.
    pub fn new(
        family: &str,
        points: f64,
        dpi: f64,
        scale: f64,
        options: FontRenderOptions,
    ) -> Self {
        let scale = if scale.is_finite() && scale > 0.0 {
            scale
        } else {
            1.0
        };
        let size = points * dpi / 72.0 * scale;
        let size_px = if size.is_finite() {
            size.clamp(MIN_SIZE_PX, MAX_SIZE_PX)
        } else {
            MIN_SIZE_PX
        };
        Self {
            family: family.to_owned(),
            styles: DEFAULT_STYLES,
            size_px,
            scale,
            options,
        }
    }

    /// Regular/Italic get `normal`, Bold/BoldItalic `bold`; each clamped to 100–1000. A bold
    /// lighter than normal is kept.
    pub fn with_weights(mut self, normal: u16, bold: u16) -> Self {
        let normal = normal.clamp(MIN_WEIGHT, MAX_WEIGHT);
        let bold = bold.clamp(MIN_WEIGHT, MAX_WEIGHT);
        for style in [FontStyle::Regular, FontStyle::Italic] {
            self.styles[style as usize].weight = normal;
        }
        for style in [FontStyle::Bold, FontStyle::BoldItalic] {
            self.styles[style as usize].weight = bold;
        }
        self
    }
}

/// Lightest face weight a spec carries; `with_weights` clamps to this.
pub const MIN_WEIGHT: u16 = 100;

/// Heaviest face weight a spec carries (Pango's Ultraheavy); `with_weights` clamps to this.
pub const MAX_WEIGHT: u16 = 1000;

/// Normal weight when neither the profile nor a style word sets one. Equal to tililix-core's
/// `DEFAULT_FONT_WEIGHT` (the crates do not depend on each other; a test keeps them equal), as
/// are the other weight constants here.
pub const DEFAULT_NORMAL_WEIGHT: u16 = 400;

/// Bold weight when the profile sets none.
pub const DEFAULT_BOLD_WEIGHT: u16 = 700;

bitflags::bitflags! {
    /// Raster choices carried in the atlas key.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
    pub struct GlyphFlags: u8 {
        /// The shaper saw a colour glyph; it is rasterised into the RGBA atlas.
        const COLOR = 1;
        /// The glyph spans two cells (emoji cover-fit, wide sprites, a fitted icon's box).
        const WIDE = 2;
        /// A Nerd icon sized by its Nerd Font constraint (`GlyphKey::constraint`) in one
        /// cell, or two with WIDE.
        const FIT = 4;
    }
}

/// Atlas cache key. No subpixel bin: glyphs are rasterised at whole-pixel origins.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct GlyphKey {
    pub font: FontId,
    pub glyph: u32,
    pub flags: GlyphFlags,
    /// The index of the glyph's Nerd constraint (`font::fit::constraint`), read only when
    /// `flags` has FIT: index 0 is itself a constraint, so FIT, not the value, says whether
    /// the glyph is fitted. 0 without FIT. Part of the key: one glyph under two constraints is
    /// two atlas entries.
    pub constraint: u16,
}

/// One user switch, plain data; tags are re-validated before reaching Pango.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct FeatureSetting {
    pub tag: [u8; 4],
    pub on: bool,
}

/// Interned final feature list (user switches + ligature override).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct FeatureSetId(pub u32);

impl FeatureSetId {
    /// No user switch, ligatures on.
    pub const DEFAULT: FeatureSetId = FeatureSetId(0);
}

/// A switch the UI may show for a font. `name` is untrusted font text: control
/// characters stripped, at most 64 chars; display it as plain text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FeatureInfo {
    pub tag: [u8; 4],
    pub name: String,
    /// The characters or ligatures the switch changes, space-separated (at most four),
    /// taken from a fixed list of terminal characters, never from font text: show them
    /// without and with the feature.
    pub preview: String,
    /// Every character or ligature the switch changes, in a fixed order: switches with equal
    /// lists are alternatives for the same characters. Accented letters are left out when
    /// a plain ASCII one changes too.
    pub changes: Vec<String>,
    /// Offered tags that give exactly the same glyphs as `tag`: not listed themselves, the
    /// switch stands for them, so a stored alias counts as this switch.
    pub aliases: Vec<[u8; 4]>,
}

/// One registry entry (font spec at a size and scale); key of the shared atlas textures.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct GridId(pub u32);

/// Cell geometry in device px, all integers; positions measured down from the cell top.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct CellMetrics {
    /// Widest advance over U+0020–U+007E, each shaped alone, rounded.
    pub width: u32,
    /// Rounded ascent + descent.
    pub height: u32,
    /// Rounded ascent.
    pub baseline: u32,
    pub underline_position: u32,
    /// At least 1.
    pub underline_thickness: u32,
    pub strikethrough_position: u32,
    /// At least 1.
    pub strikethrough_thickness: u32,
}

impl CellMetrics {
    /// Logical cell size (may be fractional); `scale` > 0.
    pub fn logical(&self, scale: f64) -> (f64, f64) {
        (
            f64::from(self.width) / scale,
            f64::from(self.height) / scale,
        )
    }

    /// (rows, cols) fitting `size_px` below `top_inset_px`; each at least 1. A zero cell
    /// dimension counts as 1 px.
    pub fn grid_size(&self, size_px: (u32, u32), top_inset_px: u32) -> (usize, usize) {
        let (width, height) = size_px;
        let rows = height.saturating_sub(top_inset_px) / self.height.max(1);
        let cols = width / self.width.max(1);
        (rows.max(1) as usize, cols.max(1) as usize)
    }

    /// The smallest device-px `(width, height)` whose [`Self::grid_size`] below
    /// `top_inset_px` is at least `cols` x `rows`: the inverse of `grid_size`.
    /// Counts below 1 and zero cell dimensions count as 1, like `grid_size`;
    /// saturates at `u32::MAX`.
    pub fn min_size_px(&self, cols: usize, rows: usize, top_inset_px: u32) -> (u32, u32) {
        let span = |cells: usize, cell: u32| {
            u32::try_from(cells.max(1))
                .unwrap_or(u32::MAX)
                .saturating_mul(cell.max(1))
        };
        (
            span(cols, self.width),
            span(rows, self.height).saturating_add(top_inset_px),
        )
    }
}

/// Pixel format of an atlas, a glyph entry or a raster.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AtlasFormat {
    /// Coverage.
    R8,
    /// Premultiplied RGBA.
    Rgba8,
}

impl AtlasFormat {
    /// 1 or 4: a row is `width × bytes_per_pixel` bytes, never padded.
    pub fn bytes_per_pixel(self) -> usize {
        match self {
            Self::R8 => 1,
            Self::Rgba8 => 4,
        }
    }
}

/// Pixel rectangle in an atlas, top-left origin.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct AtlasRect {
    pub x: u16,
    pub y: u16,
    pub w: u16,
    pub h: u16,
}

/// CPU atlas as the GL side sees it. `pixels` is `side × side × bpp`, rows top-down, no padding.
#[derive(Debug, Clone, Copy)]
pub struct AtlasView<'a> {
    pub format: AtlasFormat,
    pub side: u32,
    pub pixels: &'a [u8],
    /// Rects written since the last `mark_synced`; empty after a growth or reset (full upload due).
    pub dirty: &'a [AtlasRect],
    /// Changes only on a reset of this atlas; rects stay valid across growths.
    pub epoch: u32,
    /// Bumped by every write, growth and reset.
    pub modified: u64,
}

/// A rasterised glyph in the atlas. `left`/`top`: bitmap top-left relative to the pen
/// (x = the glyph's anchored x, y = baseline), y down. Zero-size rect = no ink.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GlyphEntry {
    pub rect: AtlasRect,
    pub left: i16,
    pub top: i16,
    pub format: AtlasFormat,
}

/// One raster output (font glyph or sprite). R8 coverage or premultiplied RGBA (RGBA byte
/// order, converted from Cairo's native ARGB32), stride = width × bpp, ≤ the format's cap.
/// Sprites use left = 0, top = −baseline (bitmap top = cell top).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GlyphBitmap {
    pub format: AtlasFormat,
    pub width: u32,
    pub height: u32,
    pub left: i32,
    pub top: i32,
    pub pixels: Vec<u8>,
}

/// Straight (non-premultiplied) sRGB colour with an alpha in 0..=1.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SrgbAlpha {
    pub rgb: [u8; 3],
    pub alpha: f32,
}

/// Cursor shape as drawn (the widget already applied hollow-when-unfocused).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CursorStyle {
    Block,
    Bar,
    Underline,
    Hollow,
}

/// Applied only when the pane is unfocused; zero = no effect. Each in 0..=1.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct UnfocusedEffects {
    pub transparency: f32,
    pub desaturation: f32,
}

/// A pane's running shader instance: names its per-pane state (buffers, load time). Minted by
/// the caller from a process-wide counter, never reused.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct SlotId(pub u64);

/// One running shader of a pane's stack: `slot` names its per-pane state (buffers, load time).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct StackEntry {
    pub slot: SlotId,
    pub shader: ShaderId,
}

/// What gtk knows of where the cells of a frame came from, for the cell-age bookkeeping.
/// The renderer adds the frame's `now_us` to make the bookkeeping's `AgeClock`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct AgeInputs {
    /// Last key-path write to the PTY (key, key repeat, IME commit); never a paste or a
    /// shortcut. Monotonic µs.
    pub typed_key_us: Option<i64>,
    /// Tililix's paste window is open at this frame.
    pub paste_open: bool,
    /// Bumped each time a Tililix viewport scroll actually moved the viewport; a change since
    /// the last frame means the user scrolled.
    pub viewport_moves: u64,
    /// The last move's shift when known: new viewport offset − old offset (negative = toward
    /// history), so new row r shows what old row r + delta showed.
    pub scroll_delta: Option<i32>,
}

/// The shader half of a frame's params.
#[derive(Debug, Clone, PartialEq)]
pub struct ShaderFrame {
    /// Running entries only (skipped ones left out), list order; never empty.
    pub stack: Vec<StackEntry>,
    /// Moves on every animation step and every wake event.
    pub anim_seq: u64,
    /// Pane time (Ghostty clocks): frame-clock time minus that of the pane's first drawn frame
    /// on any path, never reset.
    pub frame_time: Duration,
    /// This frame's instant: `glib::monotonic_time()` µs, the surface frame clock's
    /// `frame_time`.
    pub now_us: i64,
    pub inputs: PaneInputs,
    /// Inputs of the cell-age bookkeeping; read only while a running step uses cell ages.
    pub age: AgeInputs,
}

/// One step handed to `render_shaded`: a stack entry's slot with its linked programs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StackStep {
    pub slot: SlotId,
    pub program: StackProgram,
}

/// One grapheme cluster of an IME composition, placed by the caller.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct PreeditOverlayCell {
    pub col: u16,
    /// 1 or 2 columns.
    pub width: u8,
    pub text: String,
    /// The clause being converted: drawn in the selection colours, not underlined.
    pub active: bool,
}

/// An IME composition drawn on viewport row `row` as UI: over the text, the selection and
/// the URL underline, in place of the cursor, and over any shader's output.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct PreeditOverlay {
    pub row: u16,
    /// Left to right; cells reaching past the grid are not drawn.
    pub cells: Vec<PreeditOverlayCell>,
    /// Left edge of the caret bar, `0..=cols` (`cols`: flush with the row's right edge);
    /// None draws no caret.
    pub caret_col: Option<u16>,
}

/// Search highlight colours, opaque sRGB. The defaults are Ghostty's.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SearchColors {
    pub match_bg: [u8; 3],
    pub match_fg: [u8; 3],
    pub selected_bg: [u8; 3],
    pub selected_fg: [u8; 3],
}

impl Default for SearchColors {
    /// Matches black on soft yellow, the current match black on peach.
    fn default() -> Self {
        Self {
            match_bg: [0xFF, 0xE0, 0x82],
            match_fg: [0x00, 0x00, 0x00],
            selected_bg: [0xF2, 0xA5, 0x7E],
            selected_fg: [0x00, 0x00, 0x00],
        }
    }
}

/// Widget-owned half of a frame; the snapshot is the other half. Plain data, Send + 'static.
/// DECSCNM, the viewport top and the selection are NOT params: they come from the snapshot.
#[derive(Debug, Clone, PartialEq)]
pub struct FrameParams {
    /// Whole surface (header strip included), device px; equals what the presenter was resized to.
    pub size_px: (u32, u32),
    pub scale: f64,
    /// Grid origin y, device px: ceil(logical inset × scale). The strip above is cleared to `background`.
    pub top_inset_px: u32,
    pub focused: bool,
    /// After blink phase and DECTCEM; position and colour come from the snapshot.
    pub cursor_visible: bool,
    /// Hollow when unfocused (the widget decides).
    pub cursor_style: CursorStyle,
    pub selection_color: SrgbAlpha,
    /// The hovered link's underline: one `(viewport row, first col, end col exclusive)` per
    /// row it covers (a soft-wrapped OSC 8 link spans several); empty when none is hovered.
    pub hovered_url: Vec<(usize, usize, usize)>,
    pub unfocused: UnfocusedEffects,
    /// Used for every default-background pixel; always filled.
    pub background: SrgbAlpha,
    pub ligatures: bool,
    /// Interned by `FontSystem::intern_features` with this `ligatures` value.
    pub feature_set: FeatureSetId,
    /// The IME composition at the cursor. While Some, the cursor is not drawn, but the
    /// shader cursor uniforms and `cursor_drawn` still report it.
    pub preedit: Option<PreeditOverlay>,
    /// Colours of the snapshot's search highlights. Like the selection colour, they ignore
    /// the unfocused effects.
    pub search_colors: SearchColors,
    /// Some only while the pane's chain is ready; None renders unshaded.
    pub shader: Option<ShaderFrame>,
}

impl FrameParams {
    /// Hash of every field (floats by bit pattern) except `shader.frame_time`, `shader.now_us`,
    /// `shader.inputs` and `shader.age`, deterministic within one build; a frame-key component.
    /// Animation and wake events move the key through `anim_seq`, so a still shader pane whose
    /// input is unchanged renders nothing however much time passed.
    /// Destructures `self`, so a new field cannot be left out.
    pub fn key_hash(&self) -> u64 {
        self.hash_with(self.shader.as_ref())
    }

    /// `key_hash` of these params with `shader` None, without copying them.
    pub(crate) fn unshaded_key_hash(&self) -> u64 {
        self.hash_with(None)
    }

    /// `key_hash` with `shader` standing for the shader half.
    fn hash_with(&self, shader: Option<&ShaderFrame>) -> u64 {
        let Self {
            size_px,
            scale,
            top_inset_px,
            focused,
            cursor_visible,
            cursor_style,
            selection_color,
            hovered_url,
            unfocused,
            background,
            ligatures,
            feature_set,
            preedit,
            search_colors,
            shader: _,
        } = self;
        let mut h = std::hash::DefaultHasher::new();
        size_px.hash(&mut h);
        scale.to_bits().hash(&mut h);
        top_inset_px.hash(&mut h);
        focused.hash(&mut h);
        cursor_visible.hash(&mut h);
        cursor_style.hash(&mut h);
        hash_colour(selection_color, &mut h);
        hovered_url.hash(&mut h);
        unfocused.transparency.to_bits().hash(&mut h);
        unfocused.desaturation.to_bits().hash(&mut h);
        hash_colour(background, &mut h);
        ligatures.hash(&mut h);
        feature_set.hash(&mut h);
        preedit.hash(&mut h);
        search_colors.hash(&mut h);
        shader.map(|s| (&s.stack, s.anim_seq)).hash(&mut h);
        h.finish()
    }
}

/// Feeds a colour to `h`, its alpha by bit pattern.
fn hash_colour(colour: &SrgbAlpha, h: &mut impl Hasher) {
    colour.rgb.hash(h);
    colour.alpha.to_bits().hash(h);
}

/// Hash of the highlight runs a frame draws, deterministic within one build.
fn search_hash(runs: &[SearchRun]) -> u64 {
    let mut h = std::hash::DefaultHasher::new();
    runs.hash(&mut h);
    h.finish()
}

/// Everything that decides a frame's pixels. Equal key → reuse the last texture.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FrameKey {
    pub generation: u64,
    pub selection: Option<SelectionSpan>,
    /// Hash of `snapshot.visible_search()`: highlights, like the selection, do not bump the
    /// generation.
    pub search: u64,
    pub params: u64,
    pub atlas_epoch: u32,
    pub grid: GridId,
    pub metrics: CellMetrics,
    /// The viewport's `(offset, total)`: a scroll that leaves every row as it was still moves
    /// the scrollbar and the shaders' scroll uniforms.
    pub scroll: (u64, u64),
}

impl FrameKey {
    /// The selection and the search highlights are read separately because setting them does
    /// not bump the generation.
    pub fn new(
        snapshot: &Snapshot,
        params: &FrameParams,
        atlas_epoch: u32,
        grid: GridId,
        metrics: CellMetrics,
    ) -> Self {
        Self {
            generation: snapshot.generation(),
            selection: snapshot.visible_selection(),
            search: search_hash(&snapshot.visible_search()),
            params: params.key_hash(),
            atlas_epoch,
            grid,
            metrics,
            scroll: scroll_of(snapshot),
        }
    }

    /// `new` for `params` with its shader half left out, keyed on the frame's own
    /// `highlights` (not comparable with a `new` key: the runs are sorted).
    pub(crate) fn unshaded(
        snapshot: &Snapshot,
        params: &FrameParams,
        highlights: &[SearchRun],
        atlas_epoch: u32,
        grid: GridId,
        metrics: CellMetrics,
    ) -> Self {
        Self {
            generation: snapshot.generation(),
            selection: snapshot.visible_selection(),
            search: search_hash(highlights),
            params: params.unshaded_key_hash(),
            atlas_epoch,
            grid,
            metrics,
            scroll: scroll_of(snapshot),
        }
    }
}

/// The viewport numbers a frame key tracks.
fn scroll_of(snapshot: &Snapshot) -> (u64, u64) {
    let v = snapshot.viewport();
    (v.offset, v.total)
}

/// A presentation texture of a pane's pool. `gl_name` is the GL texture object name.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TargetId {
    pub gl_name: u32,
    pub slot: u8,
}

/// A GL sync object (raw `GLsync` as an integer so it can cross into GDK's Send release
/// closure). Owned: exactly one `Gl::delete_fence` / `FrameRenderer::reclaim` consumes it.
#[derive(Debug, PartialEq, Eq)]
pub struct FenceHandle(usize);

impl FenceHandle {
    /// Takes ownership of a raw `GLsync`; the caller gives up its own copy.
    pub fn from_raw(raw: usize) -> Self {
        Self(raw)
    }

    /// The raw `GLsync`, still owned by this handle.
    pub fn raw(&self) -> usize {
        self.0
    }
}

/// How a frame reaches GDK. Both are top-down and premultiplied; they differ in encoding, and
/// only `FinalPass` is right for a renderer that does not sample the texture through GL:
/// Vulkan imports an RGBA8 texture as a dmabuf without colour conversion (downloading only
/// when the export fails: `SRGB8_ALPHA8`, or no `EGL_MESA_image_dma_buf_export`), and Cairo
/// downloads it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum PresentMode {
    /// Scene target, then a final pass into premultiplied sRGB RGBA8. Correct for any renderer.
    #[default]
    FinalPass,
    /// Drawn straight into an SRGB8_ALPHA8 texture of premultiplied linear colour, to be declared
    /// srgb-linear: only a GL renderer sharing our context decodes it right, by sampling it. No
    /// second pass reads what the frame just drew, so llvmpipe never waits for its rasteriser.
    Direct,
}

/// The texture just drawn, in `mode`'s encoding; `size_px` = params.size_px.
#[derive(Debug)]
pub struct RenderedFrame {
    pub texture: TargetId,
    pub size_px: (u32, u32),
    pub fence: FenceHandle,
    pub stats: FrameStats,
    pub mode: PresentMode,
    /// Causes of the cells this frame stamped; empty on the unshaded path and with ages off.
    pub births: CauseSet,
}

/// Per-frame counters for the measurement tests and the bench sink. Summed with `add`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct FrameStats {
    pub frames_built: u32,
    pub draw_calls: u32,
    pub rows_in_frame: u32,
    pub rows_rebuilt: u32,
    pub upload_atlas_bytes: u64,
    pub upload_instance_bytes: u64,
    pub upload_image_bytes: u64,
    /// Presentation, scene and Kitty textures created during this frame (atlas textures
    /// are covered by growths/resets).
    pub texture_allocations: u32,
    /// Bytes of those textures.
    pub texture_bytes_allocated: u64,
    /// This pane after the frame: pool + scene target + Kitty images.
    pub texture_bytes_resident: u64,
    /// Kitty images, resident.
    pub image_texture_bytes: u64,
    /// Frames whose Kitty image set was the one already synced, so no planning ran.
    pub image_syncs_skipped: u32,
    pub atlas_growths: u32,
    pub atlas_resets: u32,
    pub glyphs_rasterized: u32,
    pub shape_hits: u32,
    pub shape_misses: u32,
    /// Shader passes drawn this frame; 0 on the unshaded path.
    pub shader_passes: u32,
    /// Cell-grid bytes sent to the GPU this frame: changed rows × columns × 16.
    pub grid_upload_bytes: u64,
    /// Where a timer query exists (GL 3.3 core; GLES with EXT_disjoint_timer_query);
    /// printed, never gated.
    pub gpu_time_ns: Option<u64>,
}

impl FrameStats {
    /// Saturating sum of every counter (resident bytes too: summing the panes of one frame
    /// gives the frame's total); GPU time sums the known values.
    pub fn add(&mut self, other: &FrameStats) {
        let FrameStats {
            frames_built,
            draw_calls,
            rows_in_frame,
            rows_rebuilt,
            upload_atlas_bytes,
            upload_instance_bytes,
            upload_image_bytes,
            texture_allocations,
            texture_bytes_allocated,
            texture_bytes_resident,
            image_texture_bytes,
            image_syncs_skipped,
            atlas_growths,
            atlas_resets,
            glyphs_rasterized,
            shape_hits,
            shape_misses,
            shader_passes,
            grid_upload_bytes,
            gpu_time_ns,
        } = *other;
        self.frames_built = self.frames_built.saturating_add(frames_built);
        self.draw_calls = self.draw_calls.saturating_add(draw_calls);
        self.rows_in_frame = self.rows_in_frame.saturating_add(rows_in_frame);
        self.rows_rebuilt = self.rows_rebuilt.saturating_add(rows_rebuilt);
        self.upload_atlas_bytes = self.upload_atlas_bytes.saturating_add(upload_atlas_bytes);
        self.upload_instance_bytes = self
            .upload_instance_bytes
            .saturating_add(upload_instance_bytes);
        self.upload_image_bytes = self.upload_image_bytes.saturating_add(upload_image_bytes);
        self.texture_allocations = self.texture_allocations.saturating_add(texture_allocations);
        self.texture_bytes_allocated = self
            .texture_bytes_allocated
            .saturating_add(texture_bytes_allocated);
        self.texture_bytes_resident = self
            .texture_bytes_resident
            .saturating_add(texture_bytes_resident);
        self.image_texture_bytes = self.image_texture_bytes.saturating_add(image_texture_bytes);
        self.image_syncs_skipped = self.image_syncs_skipped.saturating_add(image_syncs_skipped);
        self.atlas_growths = self.atlas_growths.saturating_add(atlas_growths);
        self.atlas_resets = self.atlas_resets.saturating_add(atlas_resets);
        self.glyphs_rasterized = self.glyphs_rasterized.saturating_add(glyphs_rasterized);
        self.shape_hits = self.shape_hits.saturating_add(shape_hits);
        self.shape_misses = self.shape_misses.saturating_add(shape_misses);
        self.shader_passes = self.shader_passes.saturating_add(shader_passes);
        self.grid_upload_bytes = self.grid_upload_bytes.saturating_add(grid_upload_bytes);
        self.gpu_time_ns = match (self.gpu_time_ns, gpu_time_ns) {
            (Some(a), Some(b)) => Some(a.saturating_add(b)),
            (a, b) => a.or(b),
        };
    }
}

/// What a pane holds right now (hidden-pane assertions).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PaneMemory {
    pub textures: u32,
    pub texture_bytes: u64,
    pub row_state_bytes: u64,
    pub instance_bytes: u64,
    pub image_texture_bytes: u64,
}

/// Font-owner counters drained by the frame into `FrameStats`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct FontStats {
    pub glyphs_rasterized: u32,
    pub atlas_growths: u32,
    pub atlas_resets: u32,
    pub shape_hits: u32,
    pub shape_misses: u32,
}

/// Why the GL side failed; `Load`/`MissingSymbol`/`Version` are startup failures.
#[derive(Debug, thiserror::Error)]
pub enum GlError {
    /// libepoxy or libEGL missing.
    #[error("cannot load {0}")]
    Load(String),
    #[error("missing GL symbol {0}")]
    MissingSymbol(String),
    #[error("needs OpenGL 3.3 or OpenGL ES 3.0, found {found}")]
    Version { found: String },
    #[error("shader compile/link failed: {0}")]
    Shader(String),
    /// One shader stopped in this pane: `SHADER_FAILURE_LIMIT` failing frames blamed on
    /// `slot`, or a buffer larger than the card allows. `message` says which.
    #[error("shader stopped in this pane: {message}")]
    ShaderFailed { slot: SlotId, message: String },
    /// `SHADER_FAILURE_LIMIT` failing frames no step could be blamed for: every shader of the
    /// pane stops.
    #[error("shaders stopped in this pane: {0}")]
    StackFailed(String),
    #[error("framebuffer incomplete: {0:#x}")]
    Framebuffer(u32),
    #[error("GL error {0:#x}")]
    Code(u32),
    #[error("GL context lost")]
    ContextLost,
    #[error("{0}")]
    Other(String),
}

/// Why a font request failed.
#[derive(Debug, thiserror::Error)]
pub enum FontError {
    #[error("no font for {0:?}")]
    NoFont(String),
    #[error("invalid font size {0}")]
    Size(f64),
    /// A font-side service that does not exist yet or failed to start.
    #[error("{0} is not available")]
    Unavailable(&'static str),
}

/// Why a frame was not drawn; the pane keeps its last texture in every case.
#[derive(Debug, thiserror::Error)]
pub enum RenderError {
    #[error(transparent)]
    Gl(#[from] GlError),
    #[error(transparent)]
    Font(#[from] FontError),
    /// All pool textures are still held by GDK: skip, keep the last texture.
    #[error("no free presentation texture")]
    PoolExhausted,
    #[error("zero-sized surface")]
    ZeroSize,
}

/// What made a cell's character appear. The discriminant is the shader constant
/// (`TILILIX_CAUSE_*`, 0 being unknown); `index()` (cause − 1) is what a texel stores in
/// bits 29–31 of word 2 and the index of per-cause arrays.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum CellCause {
    Written = 1,
    Typed = 2,
    Scrolled = 3,
    Swap = 4,
    Pasted = 5,
}

impl CellCause {
    /// Every cause, in discriminant order.
    pub const ALL: [CellCause; 5] = [
        CellCause::Written,
        CellCause::Typed,
        CellCause::Scrolled,
        CellCause::Swap,
        CellCause::Pasted,
    ];

    /// cause − 1: the stored texel value and the per-cause array index.
    pub const fn index(self) -> usize {
        self as usize - 1
    }

    /// The cause stored as `index`; None for the unused values 5–7 and beyond.
    pub const fn from_index(index: usize) -> Option<CellCause> {
        match index {
            0 => Some(CellCause::Written),
            1 => Some(CellCause::Typed),
            2 => Some(CellCause::Scrolled),
            3 => Some(CellCause::Swap),
            4 => Some(CellCause::Pasted),
            _ => None,
        }
    }
}

/// A set of causes, bit `index()` per cause.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct CauseSet(u8);

impl CauseSet {
    pub const EMPTY: CauseSet = CauseSet(0);
    pub const ALL: CauseSet = CauseSet(0b1_1111);

    /// This set plus `cause`.
    pub const fn with(self, cause: CellCause) -> CauseSet {
        CauseSet(self.0 | 1 << cause.index())
    }

    /// Adds `cause`.
    pub fn insert(&mut self, cause: CellCause) {
        *self = self.with(cause);
    }

    /// Whether `cause` is in the set.
    pub const fn contains(self, cause: CellCause) -> bool {
        self.0 & 1 << cause.index() != 0
    }

    /// No cause at all.
    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    /// Causes in either set.
    pub const fn union(self, other: CauseSet) -> CauseSet {
        CauseSet(self.0 | other.0)
    }

    /// The causes held, in `CellCause::ALL` order.
    pub fn iter(self) -> impl Iterator<Item = CellCause> {
        CellCause::ALL
            .into_iter()
            .filter(move |&c| self.contains(c))
    }
}

// Every type of this module may move to another thread.
const _: () = {
    const fn send_static<T: Send + 'static>() {}
    send_static::<FontId>();
    send_static::<FontStyle>();
    send_static::<FaceStyle>();
    send_static::<HintStyle>();
    send_static::<FontRenderOptions>();
    send_static::<FontSpec>();
    send_static::<GlyphFlags>();
    send_static::<GlyphKey>();
    send_static::<FeatureSetting>();
    send_static::<FeatureSetId>();
    send_static::<FeatureInfo>();
    send_static::<GridId>();
    send_static::<CellMetrics>();
    send_static::<AtlasFormat>();
    send_static::<AtlasRect>();
    send_static::<AtlasView<'static>>();
    send_static::<GlyphEntry>();
    send_static::<GlyphBitmap>();
    send_static::<SrgbAlpha>();
    send_static::<CursorStyle>();
    send_static::<UnfocusedEffects>();
    send_static::<ShaderFrame>();
    send_static::<AgeInputs>();
    send_static::<SlotId>();
    send_static::<StackEntry>();
    send_static::<StackStep>();
    send_static::<PreeditOverlay>();
    send_static::<SearchColors>();
    send_static::<FrameParams>();
    send_static::<FrameKey>();
    send_static::<TargetId>();
    send_static::<FenceHandle>();
    send_static::<RenderedFrame>();
    send_static::<FrameStats>();
    send_static::<CellCause>();
    send_static::<CauseSet>();
    send_static::<PaneMemory>();
    send_static::<FontStats>();
    send_static::<GlError>();
    send_static::<FontError>();
    send_static::<RenderError>();
};

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;
    use crate::shader::inputs::PaneInputs;
    use crate::shader::library::ShaderId;

    /// Fixed params differing only in `shader`.
    fn params(shader: Option<ShaderFrame>) -> FrameParams {
        let colour = SrgbAlpha {
            rgb: [30, 30, 46],
            alpha: 1.0,
        };
        FrameParams {
            size_px: (80, 40),
            scale: 1.0,
            top_inset_px: 0,
            focused: true,
            cursor_visible: true,
            cursor_style: CursorStyle::Block,
            selection_color: colour,
            hovered_url: Vec::new(),
            unfocused: UnfocusedEffects::default(),
            background: colour,
            ligatures: true,
            feature_set: FeatureSetId::DEFAULT,
            preedit: None,
            search_colors: SearchColors::default(),
            shader,
        }
    }

    /// The shader half: `(slot, shader)` entries at step `anim_seq`, pane time `ms`, instant `us`.
    fn frame(entries: &[(u64, u32)], anim_seq: u64, ms: u64, us: i64) -> Option<ShaderFrame> {
        Some(ShaderFrame {
            stack: entries
                .iter()
                .map(|&(slot, shader)| StackEntry {
                    slot: SlotId(slot),
                    shader: ShaderId::from_raw(shader),
                })
                .collect(),
            anim_seq,
            frame_time: Duration::from_millis(ms),
            now_us: us,
            inputs: PaneInputs::default(),
            age: AgeInputs::default(),
        })
    }

    #[test]
    fn key_hash_ignores_the_age_inputs() {
        let mut moved = frame(&[(1, 7)], 3, 10, 100);
        if let Some(shader) = moved.as_mut() {
            shader.age = AgeInputs {
                typed_key_us: Some(5),
                paste_open: true,
                viewport_moves: 9,
                scroll_delta: Some(-2),
            };
        }
        assert_eq!(
            params(frame(&[(1, 7)], 3, 10, 100)).key_hash(),
            params(moved).key_hash(),
            "gtk's age inputs change no pixel by themselves"
        );
    }

    #[test]
    fn key_hash_tracks_the_stack_and_the_animation_step() {
        let base = params(frame(&[(1, 7)], 0, 0, 0)).key_hash();
        assert_ne!(params(None).key_hash(), base, "shaded vs unshaded");
        assert_ne!(
            params(frame(&[(2, 7)], 0, 0, 0)).key_hash(),
            base,
            "another slot"
        );
        assert_ne!(
            params(frame(&[(1, 8)], 0, 0, 0)).key_hash(),
            base,
            "another shader"
        );
        assert_ne!(
            params(frame(&[(1, 7), (2, 9)], 0, 0, 0)).key_hash(),
            base,
            "a longer stack"
        );
        assert_ne!(
            params(frame(&[(1, 7)], 1, 0, 0)).key_hash(),
            base,
            "next step"
        );
    }

    #[test]
    fn the_unshaded_hash_is_that_of_the_params_without_a_shader() {
        assert_eq!(
            params(frame(&[(1, 7)], 3, 10, 100)).unshaded_key_hash(),
            params(None).key_hash()
        );
    }

    #[test]
    fn key_hash_ignores_pane_time_the_instant_and_the_inputs() {
        let mut moved = frame(&[(1, 7)], 3, 5_000, 9_999_999);
        if let Some(shader) = moved.as_mut() {
            shader.inputs.window_maximized = true;
            shader.inputs.key_us = Some(5);
        }
        assert_eq!(
            params(frame(&[(1, 7)], 3, 10, 100)).key_hash(),
            params(moved).key_hash()
        );
    }

    #[test]
    fn frame_stats_add_sums_shader_passes() {
        let mut sum = FrameStats {
            shader_passes: 2,
            ..FrameStats::default()
        };
        sum.add(&FrameStats {
            shader_passes: 3,
            ..FrameStats::default()
        });
        assert_eq!(sum.shader_passes, 5);
    }

    #[test]
    fn cell_causes_store_their_value_minus_one() {
        for (i, cause) in CellCause::ALL.into_iter().enumerate() {
            assert_eq!(cause as usize, i + 1, "the shader constant");
            assert_eq!(cause.index(), i);
            assert_eq!(CellCause::from_index(i), Some(cause));
        }
        for stored in [5, 6, 7, 8] {
            assert_eq!(CellCause::from_index(stored), None);
        }
    }

    #[test]
    fn cause_sets_hold_each_cause_once() {
        let set = CauseSet::EMPTY
            .with(CellCause::Typed)
            .with(CellCause::Pasted)
            .with(CellCause::Typed);
        assert!(set.contains(CellCause::Typed) && set.contains(CellCause::Pasted));
        assert!(!set.contains(CellCause::Written));
        assert_eq!(
            set.iter().collect::<Vec<_>>(),
            [CellCause::Typed, CellCause::Pasted]
        );
        assert!(CauseSet::EMPTY.is_empty() && !set.is_empty());
        assert_eq!(set.union(CauseSet::ALL), CauseSet::ALL);
        assert_eq!(CauseSet::ALL.iter().count(), 5);
        let mut grown = CauseSet::default();
        grown.insert(CellCause::Swap);
        assert_eq!(grown, CauseSet::EMPTY.with(CellCause::Swap));
    }
}
