//! Tililix shaders: a marked file's layout (its functions, its buffers, whether it reads the
//! cell grid) and the GLSL program of each function: a prelude (uniform blocks, samplers, cell
//! helpers) and a wrapper `main()` around the author's function.

use super::dialect::{
    extension_line, normalize_wrappers, precision, version_line, ShaderDialect, CURSOR_STYLES,
    GLOBALS, TEXTURE2D,
};
use super::source::ShaderSource;
use crate::types::CauseSet;

/// One function a Tililix shader may define, by its GLSL name (`bufferA` … `front`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TililixFunction {
    BufferA,
    BufferB,
    BufferC,
    BufferD,
    MoveLetter,
    Warp,
    Background,
    Cursor,
    Front,
}

impl TililixFunction {
    /// Every function, in run order within one shader.
    pub(crate) const ALL: [Self; 9] = [
        Self::BufferA,
        Self::BufferB,
        Self::BufferC,
        Self::BufferD,
        Self::MoveLetter,
        Self::Warp,
        Self::Background,
        Self::Cursor,
        Self::Front,
    ];

    /// The buffers, A to D.
    pub(crate) const BUFFERS: [Self; 4] =
        [Self::BufferA, Self::BufferB, Self::BufferC, Self::BufferD];

    /// The functions that draw: a marked file needs one (buffers alone draw nothing).
    pub(crate) const DRAWING: [Self; 5] = [
        Self::MoveLetter,
        Self::Warp,
        Self::Background,
        Self::Cursor,
        Self::Front,
    ];

    /// The GLSL name the author defines.
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::BufferA => "bufferA",
            Self::BufferB => "bufferB",
            Self::BufferC => "bufferC",
            Self::BufferD => "bufferD",
            Self::MoveLetter => "moveLetter",
            Self::Warp => "warp",
            Self::Background => "background",
            Self::Cursor => "cursor",
            Self::Front => "front",
        }
    }

    /// The function a GLSL identifier names, exact case.
    pub(crate) fn from_name(name: &[u8]) -> Option<Self> {
        Self::ALL.into_iter().find(|f| f.name().as_bytes() == name)
    }

    fn bit(self) -> u16 {
        1 << self as u16
    }
}

/// A set of `TililixFunction`s.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct TililixFunctions(u16);

impl TililixFunctions {
    /// Whether the file defines `function`.
    pub fn has(self, function: TililixFunction) -> bool {
        self.0 & function.bit() != 0
    }

    pub(crate) fn insert(&mut self, function: TililixFunction) {
        self.0 |= function.bit();
    }

    /// The functions present, in run order (`TililixFunction`'s declaration order).
    pub fn iter(self) -> impl Iterator<Item = TililixFunction> {
        TililixFunction::ALL
            .into_iter()
            .filter(move |function| self.has(*function))
    }
}

/// A buffer's texture size.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BufferSize {
    /// The whole pane (header strip included) in device px; cleared when that pixel size
    /// changes.
    Pane,
    /// Fixed texels, each side 1..=`MAX_BUFFER_SIDE`.
    Fixed { width: u32, height: u32 },
}

/// A buffer's float format: `Half` is RGBA16F, `Full` RGBA32F.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BufferPrecision {
    Half,
    Full,
}

/// One buffer's `#pragma tililix buffer` options; a buffer without a pragma is pane-sized and
/// 16-bit.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct BufferSpec {
    pub size: BufferSize,
    pub precision: BufferPrecision,
}

impl BufferSpec {
    /// A buffer function without a pragma: pane-sized, 16-bit.
    pub(crate) const DEFAULT: Self = Self {
        size: BufferSize::Pane,
        precision: BufferPrecision::Half,
    };
}

/// `#pragma tililix cell-age`: the shader's effects on cells born of `causes` end within
/// `settle_ms`, so an unfocused pane keeps drawing that long after such a birth.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct CellAgeSpec {
    /// 1..=10_000.
    pub settle_ms: u32,
    /// Never empty: no cause word means all five.
    pub causes: CauseSet,
}

/// What `validate` found in a file with the marker. Invariants: `buffers[i]` is `Some`
/// exactly when `functions` has buffer i (A = 0), and `functions` holds at least one of
/// `moveLetter`, `warp`, `background`, `cursor`, `front`. `uses_age` implies `uses_grid`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TililixLayout {
    pub functions: TililixFunctions,
    pub buffers: [Option<BufferSpec>; 4],
    pub uses_grid: bool,
    /// Reads cell ages: an age name outside comments or the cell-age pragma. Implies
    /// `uses_grid`.
    pub uses_age: bool,
    /// The cell-age pragma, when the file has one.
    pub cell_age: Option<CellAgeSpec>,
}

/// Texel format of an embedded image.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ImageFormat {
    /// One byte per texel, sampled as `.r` in 0..1 (`.g`, `.b` 0, `.a` 1), as stored: no
    /// colour-space conversion (a height, a mask, a grey level the shader maps itself).
    R8,
    /// R, G, B, A bytes per texel. Colour is sRGB-encoded, as in an image file, and samples
    /// as linear light (stored as `SRGB8_ALPHA8`, so filtering and mipmaps average in linear
    /// space), the space Tililix functions return colours in and `picture` arrives in. Alpha
    /// samples as stored, straight (not premultiplied). A `format indexed` image (palette
    /// and packed indices in the pragma) arrives expanded to this, opaque.
    Rgba8,
}

impl ImageFormat {
    /// The pragma word naming each format, exact case.
    pub(crate) fn from_name(name: &[u8]) -> Option<Self> {
        match name {
            b"r8" => Some(Self::R8),
            b"rgba8" => Some(Self::Rgba8),
            _ => None,
        }
    }

    /// Bytes per texel in the pragma data.
    pub fn bytes_per_texel(self) -> usize {
        match self {
            Self::R8 => 1,
            Self::Rgba8 => 4,
        }
    }
}

/// One `#pragma tililix image`, decoded: the renderer declares `uniform sampler2D <name>;` in
/// every pass of the shader and uploads `texels` once per library entry, wrapping (`REPEAT`)
/// on both axes, trilinear with mipmaps. Row 0 of the data (the image's top row, as image
/// tools write it) is the first row uploaded, so it sits at texture coordinate v = 0: since
/// `fragCoord.y` grows upwards, `texture(name, fragCoord / size)` shows the image upside down
/// and `vec2(u, 1.0 - v)` shows it upright. Invariant: `texels` holds exactly
/// width × height × `format.bytes_per_texel()` bytes, row 0 first.
#[derive(Clone, PartialEq, Eq)]
pub struct ShaderImage {
    name: String,
    size: (u32, u32),
    format: ImageFormat,
    texels: Vec<u8>,
}

impl ShaderImage {
    /// Pre: `texels` has the length the invariant asks for (`validate` checks it).
    pub(crate) fn new(
        name: String,
        size: (u32, u32),
        format: ImageFormat,
        texels: Vec<u8>,
    ) -> Self {
        Self {
            name,
            size,
            format,
            texels,
        }
    }

    /// The sampler's GLSL name.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// (width, height) in texels, each 1..=`MAX_IMAGE_SIDE`.
    pub fn size(&self) -> (u32, u32) {
        self.size
    }

    pub fn format(&self) -> ImageFormat {
        self.format
    }

    /// Tight rows, row 0 (the image's top) first.
    pub fn texels(&self) -> &[u8] {
        &self.texels
    }
}

/// Name, size and format: the texels may be 256 KiB.
impl std::fmt::Debug for ShaderImage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ShaderImage")
            .field("name", &self.name)
            .field("size", &self.size)
            .field("format", &self.format)
            .finish()
    }
}

/// Largest side of a fixed-size buffer, texels.
pub const MAX_BUFFER_SIDE: u32 = 512;
/// Largest side of an embedded image, texels.
pub const MAX_IMAGE_SIDE: u32 = 512;
/// Most images one shader embeds: they take texture units 13 and 14 (GL 3.3 and ES 3.0
/// guarantee 16).
pub const MAX_IMAGES: usize = 2;
/// `glUniformBlockBinding` index of `TililixPane` (Ghostty's `Globals` is 1).
pub const TILILIX_PANE_BINDING: u32 = 2;
/// `glUniformBlockBinding` index of `TililixShader`.
pub const TILILIX_SHADER_BINDING: u32 = 3;

/// The two Tililix uniform blocks, std140; bound with `glUniformBlockBinding` to
/// `TILILIX_PANE_BINDING` and `TILILIX_SHADER_BINDING` (GLSL 330 and ES 3.0 lack `binding =`).
const TILILIX_BLOCKS: &str = "layout(std140) uniform TililixPane {
    vec4  tililixPaneRect;
    vec4  tililixPaneContextColor;
    vec4  tililixTabContextColor;
    vec4  tililixCursorMoved;
    vec2  tililixTabSize;
    vec2  tililixCellSize;
    ivec2 tililixGridSize;
    ivec2 tililixCursorCell;
    vec2  tililixClickPosition;
    float tililixTabTime;
    float tililixTimeDelta;
    float tililixKeyAge;
    float tililixOutputAge;
    int   tililixOutputRate;
    float tililixBellAge;
    float tililixNotificationAge;
    float tililixClickAge;
    int   tililixMouseButtons;
    float tililixSizeAge;
    float tililixCellSizeAge;
    int   tililixMaximized;
    int   tililixScrollOffset;
    int   tililixScrollbackRows;
    int   tililixAtBottom;
    uint  tililixTitleHash;
    float tililixTitleAge;
    uint  tililixTabNameHash;
    float tililixTabNameAge;
    uint  tililixDirectoryHash;
    float tililixDirectoryAge;
    int   tililixEdges;
    int   tililixNeighbours;
    int   tililixPaneCount;
    int   tililixPaneIndex;
    int   tililixCursorDrawn;
    vec4  tililixCellArea;
    int   tililixDirectoryWorld;
    int   tililixDirectoryDepth;
    uint  tililixDirectoryTail;
    uvec4 tililixDirectoryNames[2];
    uint  tililixNowMs;
    int   tililixTypedCount;
    uvec4 tililixTypedCells[16];
};
layout(std140) uniform TililixShader {
    ivec4 tililixBufferFrame;
    float tililixLoadTime;
};
";

/// The prelude's constants: clock period, grid style and flag bits, cell causes, edges,
/// output rates, mouse buttons, directory worlds.
const CONSTANTS: &str = "#define TILILIX_CLOCK_PERIOD 8192.0
#define TILILIX_STYLE_BOLD 1u
#define TILILIX_STYLE_ITALIC 2u
#define TILILIX_STYLE_FAINT 4u
#define TILILIX_STYLE_UNDERLINE 8u
#define TILILIX_STYLE_STRIKETHROUGH 16u
#define TILILIX_CELL_SELECTED 1u
#define TILILIX_CELL_CURSOR 2u
#define TILILIX_CELL_WIDE_SECOND_HALF 4u
#define TILILIX_CELL_MORE 8u
#define TILILIX_CELL_SCHEME_BACKGROUND 16u
#define TILILIX_CAUSE_UNKNOWN 0u
#define TILILIX_CAUSE_WRITTEN 1u
#define TILILIX_CAUSE_TYPED 2u
#define TILILIX_CAUSE_SCROLLED 3u
#define TILILIX_CAUSE_SWAP 4u
#define TILILIX_CAUSE_PASTED 5u
#define TILILIX_EDGE_LEFT 1
#define TILILIX_EDGE_RIGHT 2
#define TILILIX_EDGE_TOP 4
#define TILILIX_EDGE_BOTTOM 8
#define TILILIX_OUTPUT_QUIET 0
#define TILILIX_OUTPUT_NORMAL 1
#define TILILIX_OUTPUT_FLOODING 2
#define TILILIX_BUTTON_LEFT 1
#define TILILIX_BUTTON_MIDDLE 2
#define TILILIX_BUTTON_RIGHT 4
#define TILILIX_WORLD_UNKNOWN 0
#define TILILIX_WORLD_ROOT 1
#define TILILIX_WORLD_HOME 2
";

/// Samplers of every Tililix program, units 0–4. GLSL 330 and ES 3.0 have no `binding =`, so
/// the renderer sets each unit by name with `glUniform1i`.
const SAMPLERS: &str = "uniform sampler2D tililixPicture;
uniform sampler2D tililixText;
uniform sampler2D tililixCursor;
uniform sampler2D tililixCursorLayer;
uniform highp usampler2D tililixGrid;
";

/// A buffer's sampler (units 5–8), declared only when the file has the buffer.
const BUFFER_SAMPLERS: [&str; 4] = [
    "uniform sampler2D BufferA;\n",
    "uniform sampler2D BufferB;\n",
    "uniform sampler2D BufferC;\n",
    "uniform sampler2D BufferD;\n",
];

/// The wrappers' own samplers: opacity limit (9), shift sum so far (10), the warp's text and
/// cursor sources (11, 12).
const PRIVATE_SAMPLERS: &str = "uniform sampler2D _tl_limit;
uniform sampler2D _tl_shift_in;
uniform sampler2D _tl_warp_text;
uniform sampler2D _tl_warp_cursor;
";

/// Size of the target being drawn, device px; set per draw.
const PASS_SIZE: &str = "uniform vec2 tililixPassSize;\n";

/// The cell helpers. The grid texture holds row 0 (the top row) at texel y 0; fragment
/// positions are pane px, y up from the pane's bottom-left, and the grid's top-left corner is
/// the top-left of `tililixCellArea` (below the header strip of a split tab). A cell's age and
/// cause are unknown together: off the grid, birth 0, a birth 2³¹ ms or more before
/// `tililixNowMs` (the sweep keeps every birth younger), or a stored cause past pasted.
const HELPERS: &str =
    "struct TililixCell { uint codepoint; vec3 fg; vec3 bg; uint style; uint flags; };
vec3 _tl_rgb(uint word) {
    return vec3(uvec3(word, word >> 8u, word >> 16u) & 255u) / 255.0;
}
TililixCell tililixCell(ivec2 cell) {
    if (any(lessThan(cell, ivec2(0))) || any(greaterThanEqual(cell, tililixGridSize))) {
        return TililixCell(0u, vec3(0.0), vec3(0.0), 0u, 0u);
    }
    uvec4 texel = texelFetch(tililixGrid, cell, 0);
    return TililixCell(texel.r, _tl_rgb(texel.g), _tl_rgb(texel.b), texel.g >> 24u, (texel.b >> 24u) & 31u);
}
ivec2 tililixCellAt(vec2 fragCoord) {
    vec2 top = vec2(tililixCellArea.x, tililixCellArea.y + tililixCellArea.w);
    return ivec2(floor(vec2(fragCoord.x - top.x, top.y - fragCoord.y) / tililixCellSize));
}
vec4 tililixCellRect(ivec2 cell) {
    vec2 top = vec2(tililixCellArea.x, tililixCellArea.y + tililixCellArea.w);
    return vec4(top.x + float(cell.x) * tililixCellSize.x,
                top.y - float(cell.y + 1) * tililixCellSize.y, tililixCellSize);
}
bool tililixCellIs(TililixCell c, uint flag) { return (c.flags & flag) != 0u; }
bool tililixCellStyled(TililixCell c, uint style) { return (c.style & style) != 0u; }
uint _tl_birth(ivec2 cell) {
    if (any(lessThan(cell, ivec2(0))) || any(greaterThanEqual(cell, tililixGridSize))) {
        return 0u;
    }
    uvec4 texel = texelFetch(tililixGrid, cell, 0);
    bool known = texel.a != 0u && tililixNowMs - texel.a < 0x80000000u && (texel.b >> 29u) < 5u;
    return known ? texel.a : 0u;
}
float tililixCellAge(ivec2 cell) {
    uint birth = _tl_birth(cell);
    return birth == 0u ? -1.0 : float(tililixNowMs - birth) / 1000.0;
}
uint tililixCellCause(ivec2 cell) {
    if (_tl_birth(cell) == 0u) {
        return TILILIX_CAUSE_UNKNOWN;
    }
    return (texelFetch(tililixGrid, cell, 0).b >> 29u) + 1u;
}
ivec2 tililixTypedCell(int i) {
    if (i < 0 || i >= min(tililixTypedCount, 16)) {
        return ivec2(-1);
    }
    return ivec2(tililixTypedCells[i].xy);
}
float tililixTypedAge(int i) {
    if (i < 0 || i >= min(tililixTypedCount, 16)) {
        return -1.0;
    }
    return float(tililixNowMs - tililixTypedCells[i].z) / 1000.0;
}
";

/// Every wrapper's colour output.
const OUTPUT: &str = "layout(location = 0) out vec4 _fragColor;\n";

/// `moveLetter`'s pass: one texel per cell (row 0 at y 0), adding its shift to the sum so far.
const MOVE_LETTER_MAIN: &str = "void main() {
    ivec2 cell = ivec2(gl_FragCoord.xy);
    _fragColor = vec4(texelFetch(_tl_shift_in, cell, 0).xy + moveLetter(cell), 0.0, 0.0);
}
";

/// `warp`'s pass: text and cursor pictures taken at `warp(p)`, transparent on both outputs
/// when that point leaves `[0, tililixPassSize)`.
const WARP_MAIN: &str = "layout(location = 1) out vec4 _tl_cursor_out;
void main() {
    vec2 ink = warp(gl_FragCoord.xy);
    if (any(lessThan(ink, vec2(0.0))) || any(greaterThanEqual(ink, tililixPassSize))) {
        _fragColor = vec4(0.0);
        _tl_cursor_out = vec4(0.0);
        return;
    }
    _fragColor = texture(_tl_warp_text, ink / tililixPassSize);
    _tl_cursor_out = texture(_tl_warp_cursor, ink / tililixPassSize);
}
";

/// The prototype of `function` and the `main()` that calls it.
fn wrapper(function: TililixFunction) -> String {
    let name = function.name();
    match function {
        TililixFunction::BufferA
        | TililixFunction::BufferB
        | TililixFunction::BufferC
        | TililixFunction::BufferD => format!(
            "vec4 {name}(vec2 fragCoord);\n{OUTPUT}void main() {{ _fragColor = {name}(gl_FragCoord.xy); }}\n"
        ),
        TililixFunction::MoveLetter => {
            format!("vec2 moveLetter(ivec2 cell);\n{OUTPUT}{MOVE_LETTER_MAIN}")
        }
        TililixFunction::Warp => format!("vec2 warp(vec2 fragCoord);\n{OUTPUT}{WARP_MAIN}"),
        TililixFunction::Background | TililixFunction::Cursor | TililixFunction::Front => format!(
            "vec4 {name}(vec2 fragCoord, vec4 picture);\n{OUTPUT}void main() {{\n    \
             ivec2 pixel = ivec2(gl_FragCoord.xy);\n    \
             vec4 c = {name}(gl_FragCoord.xy, texelFetch(tililixPicture, pixel, 0));\n    \
             float l = texelFetch(_tl_limit, pixel, 0).r;\n    \
             _fragColor = c.a > l ? c * (l / c.a) : c;\n}}\n"
        ),
    }
}

/// `text` with each physical line inside `lines` (first, last; 1-based, sorted, disjoint, as
/// `pragma_lines` keeps them) emptied down to a line end, so line numbers do not move. Lines
/// end as validation counts them: LF, CR LF (kept as LF) or a lone CR. Linear: a file of
/// image data may hold a hundred thousand pragma lines.
fn blank_lines(text: &str, lines: &[(usize, usize)]) -> String {
    let mut out = String::with_capacity(text.len());
    let mut next = 0;
    let mut blanked = |number: usize| {
        while lines.get(next).is_some_and(|&(_, last)| last < number) {
            next += 1;
        }
        lines
            .get(next)
            .is_some_and(|&(first, last)| (first..=last).contains(&number))
    };
    let (mut number, mut start) = (1, 0);
    let bytes = text.as_bytes();
    let mut at = 0;
    while at < bytes.len() {
        let end = match bytes[at] {
            b'\n' => at + 1,
            b'\r' if bytes.get(at + 1) == Some(&b'\n') => at + 2,
            b'\r' => at + 1,
            _ => {
                at += 1;
                continue;
            }
        };
        let kept = if !blanked(number) {
            &text[start..end]
        } else if bytes[at] == b'\r' && end == at + 1 {
            "\r"
        } else {
            "\n"
        };
        out.push_str(kept);
        number += 1;
        start = end;
        at = end;
    }
    if !blanked(number) {
        out.push_str(&text[start..]);
    }
    out
}

/// The Tililix prelude pieces that declare names, for the image-name tests.
#[cfg(test)]
pub(crate) fn prelude_for_tests() -> String {
    [
        TILILIX_BLOCKS,
        TEXTURE2D,
        CONSTANTS,
        SAMPLERS,
        &BUFFER_SAMPLERS.concat(),
        PASS_SIZE,
        HELPERS,
    ]
    .concat()
}

/// One function's fragment program text: the dialect head, Ghostty's `Globals`, both Tililix
/// blocks, the prelude, the samplers of the file's buffers and images, the ES `normalize`
/// wrappers when needed, the wrapper `main()`, `#line 1`, then the user text with every
/// `#pragma tililix…` line emptied. Pre: `source.tililix()` has `function` (else the program fails to link).
pub fn assemble_tililix(
    dialect: ShaderDialect,
    source: &ShaderSource,
    function: TililixFunction,
) -> String {
    let buffers = source.tililix().map_or([None; 4], |layout| layout.buffers);
    let mut text = [
        version_line(dialect),
        extension_line(dialect),
        precision(dialect),
        GLOBALS,
        TILILIX_BLOCKS,
        CURSOR_STYLES,
        TEXTURE2D,
        CONSTANTS,
        SAMPLERS,
    ]
    .concat();
    for (spec, sampler) in buffers.iter().zip(BUFFER_SAMPLERS) {
        if spec.is_some() {
            text.push_str(sampler);
        }
    }
    for image in source.images() {
        text.push_str(&format!("uniform sampler2D {};\n", image.name()));
    }
    for piece in [
        PRIVATE_SAMPLERS,
        PASS_SIZE,
        HELPERS,
        normalize_wrappers(dialect, source),
    ] {
        text.push_str(piece);
    }
    text.push_str(&wrapper(function));
    text.push_str("#line 1\n");
    text.push_str(&blank_lines(source.text(), source.pragma_lines()));
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shader::dialect::{ShaderDialect, CURSOR_STYLES, GLOBALS};
    use crate::shader::source::{validate, ShaderSource};

    const ES: &str = "precision highp float;\nprecision highp int;\nprecision highp sampler2D;\n";

    const BACKGROUND_WRAPPER: &str = "vec4 background(vec2 fragCoord, vec4 picture);
layout(location = 0) out vec4 _fragColor;
void main() {
    ivec2 pixel = ivec2(gl_FragCoord.xy);
    vec4 c = background(gl_FragCoord.xy, texelFetch(tililixPicture, pixel, 0));
    float l = texelFetch(_tl_limit, pixel, 0).r;
    _fragColor = c.a > l ? c * (l / c.a) : c;
}
";

    const MOVE_LETTER_WRAPPER: &str = "vec2 moveLetter(ivec2 cell);
layout(location = 0) out vec4 _fragColor;
void main() {
    ivec2 cell = ivec2(gl_FragCoord.xy);
    _fragColor = vec4(texelFetch(_tl_shift_in, cell, 0).xy + moveLetter(cell), 0.0, 0.0);
}
";

    const WARP_WRAPPER: &str = "vec2 warp(vec2 fragCoord);
layout(location = 0) out vec4 _fragColor;
layout(location = 1) out vec4 _tl_cursor_out;
void main() {
    vec2 ink = warp(gl_FragCoord.xy);
    if (any(lessThan(ink, vec2(0.0))) || any(greaterThanEqual(ink, tililixPassSize))) {
        _fragColor = vec4(0.0);
        _tl_cursor_out = vec4(0.0);
        return;
    }
    _fragColor = texture(_tl_warp_text, ink / tililixPassSize);
    _tl_cursor_out = texture(_tl_warp_cursor, ink / tililixPassSize);
}
";

    fn heads() -> Vec<(ShaderDialect, String)> {
        vec![
            (ShaderDialect::Glsl430Core, "#version 430 core\n".to_owned()),
            (
                ShaderDialect::Glsl330Core { pack420: false },
                "#version 330 core\n".to_owned(),
            ),
            (
                ShaderDialect::Glsl330Core { pack420: true },
                "#version 330 core\n#extension GL_ARB_shading_language_420pack : enable\n"
                    .to_owned(),
            ),
            (
                ShaderDialect::Essl31 {
                    version: (3, 1),
                    implicit_conversions: true,
                },
                format!(
                    "#version 310 es\n#extension GL_EXT_shader_implicit_conversions : enable\n{ES}"
                ),
            ),
            (
                ShaderDialect::Essl31 {
                    version: (3, 2),
                    implicit_conversions: false,
                },
                format!("#version 320 es\n{ES}"),
            ),
            (ShaderDialect::Essl30, format!("#version 300 es\n{ES}")),
        ]
    }

    fn source(text: &str) -> ShaderSource {
        validate(text.as_bytes().to_vec()).unwrap_or_else(|e| panic!("{text:?}: {e}"))
    }

    /// A marked file with every function and all four buffers.
    fn every() -> ShaderSource {
        source(
            "#pragma tililix\n\
             vec4 bufferA(vec2 p) { return vec4(0.0); }\n\
             vec4 bufferB(vec2 p) { return vec4(0.0); }\n\
             vec4 bufferC(vec2 p) { return vec4(0.0); }\n\
             vec4 bufferD(vec2 p) { return vec4(0.0); }\n\
             vec2 moveLetter(ivec2 c) { return vec2(0.0); }\n\
             vec2 warp(vec2 p) { return p; }\n\
             vec4 background(vec2 p, vec4 c) { return c; }\n\
             vec4 cursor(vec2 p, vec4 c) { return c; }\n\
             vec4 front(vec2 p, vec4 c) { return c; }\n",
        )
    }

    /// Every fixture of `tests/shaders/tililix`, sorted: (file name, text, expect line). Line 1
    /// is `// expect: builds`, `// expect: compile error` or `// expect: invalid: <error>`.
    pub(super) fn fixtures() -> Vec<(String, String, String)> {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/shaders/tililix");
        let mut out: Vec<(String, String, String)> = std::fs::read_dir(&dir)
            .expect("the fixture folder")
            .map(|entry| entry.expect("an entry").path())
            .filter(|path| path.extension().is_some_and(|e| e == "glsl"))
            .map(|path| {
                let text = std::fs::read_to_string(&path).expect("a UTF-8 fixture");
                let expect = text
                    .lines()
                    .next()
                    .and_then(|line| line.strip_prefix("// expect: "))
                    .expect("an expect line")
                    .to_owned();
                let name = path
                    .file_name()
                    .expect("a name")
                    .to_string_lossy()
                    .into_owned();
                (name, text, expect)
            })
            .collect();
        out.sort();
        out
    }

    /// Fixtures without the marker: Ghostty shaders whatever their function names.
    const UNMARKED: [&str; 1] = ["ghostty_named_background.glsl"];

    #[test]
    fn tililix_fixtures_validate_as_their_expect_line() {
        let fixtures = fixtures();
        assert_eq!(fixtures.len(), 31);
        for (name, text, expect) in &fixtures {
            let got = validate(text.as_bytes().to_vec());
            match expect.as_str() {
                "builds" | "compile error" => {
                    let marked = !UNMARKED.contains(&name.as_str());
                    assert!(
                        got.as_ref().is_ok_and(|s| s.tililix().is_some() == marked),
                        "{name}: {got:?}"
                    )
                }
                other => {
                    let error = other
                        .strip_prefix("invalid: ")
                        .unwrap_or_else(|| panic!("{name}: unknown expect line {other:?}"));
                    assert_eq!(
                        got.map(|_| ()).map_err(|e| e.to_string()),
                        Err(error.to_owned()),
                        "{name}"
                    )
                }
            }
        }
        let grid = |name: &str| {
            let (_, text, _) = fixtures.iter().find(|f| f.0 == name).expect("the fixture");
            source(text).tililix().map(|layout| layout.uses_grid)
        };
        assert_eq!(
            [
                "flood_grid.glsl",
                "flood_nogrid.glsl",
                "grid_reader.glsl",
                "background_only.glsl",
                "cell_age_reader.glsl",
            ]
            .map(grid),
            [Some(true), Some(false), Some(true), Some(false), Some(true)]
        );
    }

    #[test]
    fn tililix_assemble_exact_prelude_per_dialect() {
        let text = "#pragma tililix\n#pragma tililix buffer C size 4x4\n\
                    vec4 bufferA(vec2 p) { return vec4(0.0); }\n\
                    vec4 bufferC(vec2 p) { return vec4(1.0); }\n\
                    vec4 background(vec2 p, vec4 c) { return c; }\n";
        let user = "\n\nvec4 bufferA(vec2 p) { return vec4(0.0); }\n\
                    vec4 bufferC(vec2 p) { return vec4(1.0); }\n\
                    vec4 background(vec2 p, vec4 c) { return c; }\n";
        let marked = source(text);
        for (dialect, head) in heads() {
            let expected = format!(
                "{head}{GLOBALS}{TILILIX_BLOCKS}{CURSOR_STYLES}#define texture2D texture\n\
                 {CONSTANTS}{SAMPLERS}uniform sampler2D BufferA;\nuniform sampler2D BufferC;\n\
                 {PRIVATE_SAMPLERS}uniform vec2 tililixPassSize;\n{HELPERS}{BACKGROUND_WRAPPER}\
                 #line 1\n{user}"
            );
            assert_eq!(
                assemble_tililix(dialect, &marked, TililixFunction::Background),
                expected,
                "{dialect:?}"
            );
        }
    }

    #[test]
    fn tililix_assemble_wrapper_per_function() {
        let every = every();
        let wrapper = |f| {
            let program = assemble_tililix(ShaderDialect::Essl30, &every, f);
            let start = program.find(HELPERS).expect("helpers") + HELPERS.len();
            let end = program.find("#line 1\n").expect("the line directive");
            program[start..end].to_owned()
        };
        assert_eq!(
            wrapper(TililixFunction::BufferB),
            "vec4 bufferB(vec2 fragCoord);\nlayout(location = 0) out vec4 _fragColor;\n\
             void main() { _fragColor = bufferB(gl_FragCoord.xy); }\n"
        );
        assert_eq!(wrapper(TililixFunction::MoveLetter), MOVE_LETTER_WRAPPER);
        assert_eq!(wrapper(TililixFunction::Warp), WARP_WRAPPER);
        assert_eq!(wrapper(TililixFunction::Background), BACKGROUND_WRAPPER);
        assert_eq!(
            wrapper(TililixFunction::Cursor),
            BACKGROUND_WRAPPER.replace("background", "cursor")
        );
        assert_eq!(
            wrapper(TililixFunction::Front),
            BACKGROUND_WRAPPER.replace("background", "front")
        );
        for f in TililixFunction::ALL {
            let program = assemble_tililix(ShaderDialect::Glsl430Core, &every, f);
            assert!(
                !program.contains("iChannel0") && !program.contains("mainImage"),
                "{f:?}"
            );
            assert_eq!(program.matches("out vec4 _fragColor;").count(), 1, "{f:?}");
            assert_eq!(
                program.contains("_tl_cursor_out"),
                f == TililixFunction::Warp
            );
            for buffer in ["BufferA", "BufferB", "BufferC", "BufferD"] {
                assert!(program.contains(&format!("uniform sampler2D {buffer};\n")));
            }
        }
    }

    #[test]
    fn tililix_assemble_blanks_pragma_lines_and_keeps_line_numbers() {
        let text = "// koi\n#pragma tililix\n#pragma tililix buffer A \\\n  size 8x8\r\n\
                    vec4 bufferA(vec2 p) { return vec4(0.0); }\n\
                    #pragma tililix buffer B /* two\nlines */\n\
                    vec4 bufferB(vec2 p) { return vec4(0.0); }\n\
                    vec4 front(vec2 p, vec4 c) { return c; }";
        let user = "// koi\n\n\n\nvec4 bufferA(vec2 p) { return vec4(0.0); }\n\n\n\
                    vec4 bufferB(vec2 p) { return vec4(0.0); }\n\
                    vec4 front(vec2 p, vec4 c) { return c; }";
        let marked = source(text);
        for f in [
            TililixFunction::BufferA,
            TililixFunction::BufferB,
            TililixFunction::Front,
        ] {
            let program = assemble_tililix(ShaderDialect::Glsl430Core, &marked, f);
            assert!(program.ends_with(&format!("\n#line 1\n{user}")), "{f:?}");
            assert_eq!(program.matches("#line").count(), 1);
            assert!(!program.contains("#pragma"));
        }
    }

    #[test]
    fn tililix_assemble_blanks_pragma_lines_ended_by_a_lone_carriage_return() {
        let marked = source(
            "// koi\r#pragma tililix\r#pragma tililix buffer A\r\
             vec4 bufferA(vec2 p) { return vec4(0.0); }\r\
             vec4 front(vec2 p, vec4 c) { return c; }\r",
        );
        let program = assemble_tililix(ShaderDialect::Glsl430Core, &marked, TililixFunction::Front);
        assert!(program.ends_with(
            "\n#line 1\n// koi\r\r\rvec4 bufferA(vec2 p) { return vec4(0.0); }\r\
             vec4 front(vec2 p, vec4 c) { return c; }\r"
        ));
    }

    #[test]
    fn tililix_assemble_declares_every_image_in_every_function() {
        let text = "#pragma tililix\n\
                    #pragma tililix image rocks size 1x1 format r8\n\
                    #pragma tililix image rocks data 00\n\
                    #pragma tililix buffer A size 2x2\n\
                    #pragma tililix image moss size 1x2 format r8\n\
                    #pragma tililix image moss data 01ff\n\
                    vec4 bufferA(vec2 p) { return texture(rocks, p); }\n\
                    vec2 warp(vec2 p) { return p + texture(moss, p).r; }\n\
                    vec4 front(vec2 p, vec4 c) { return c; }\n";
        let user = "\n\n\n\n\n\nvec4 bufferA(vec2 p) { return texture(rocks, p); }\n\
                    vec2 warp(vec2 p) { return p + texture(moss, p).r; }\n\
                    vec4 front(vec2 p, vec4 c) { return c; }\n";
        let marked = source(text);
        for f in marked.tililix().expect("marked").functions.iter() {
            let program = assemble_tililix(ShaderDialect::Essl30, &marked, f);
            let samplers = format!(
                "uniform sampler2D BufferA;\nuniform sampler2D rocks;\n\
                 uniform sampler2D moss;\n{PRIVATE_SAMPLERS}"
            );
            assert!(program.contains(&samplers), "{f:?}");
            assert!(program.ends_with(&format!("\n#line 1\n{user}")), "{f:?}");
        }
    }

    #[test]
    fn tililix_assemble_normalize_wrappers_on_es_only() {
        let marked = source(
            "#pragma tililix\nvec2 normalize(vec2 v, float k) { return v * k; }\n\
             vec4 front(vec2 p, vec4 c) { return c; }\n",
        );
        for (dialect, _) in heads() {
            let program = assemble_tililix(dialect, &marked, TililixFunction::Front);
            let es = matches!(
                dialect,
                ShaderDialect::Essl31 { .. } | ShaderDialect::Essl30
            );
            let define = program.find("#define normalize _tl_normalize\n");
            assert_eq!(define.is_some(), es, "{dialect:?}");
            if let Some(at) = define {
                assert!(program.find(HELPERS).expect("helpers") < at);
                assert!(at < program.find("void main()").expect("the wrapper"));
            }
        }
    }

    proptest::proptest! {
        #![proptest_config(proptest::prelude::ProptestConfig::with_cases(256))]

        #[test]
        fn tililix_assemble_keeps_line_numbers(
            lines in proptest::collection::vec(proptest::prop_oneof![
                proptest::prelude::Just("#pragma tililix buffer A \\"),
                proptest::prelude::Just("#pragma tililix buffer B size 8x8"),
                proptest::prelude::Just("  size 4x4"),
                proptest::prelude::Just("/* a"),
                proptest::prelude::Just("b */"),
                proptest::prelude::Just("// c"),
                proptest::prelude::Just(""),
                proptest::prelude::Just("float x;\\"),
                proptest::prelude::Just("vec4 bufferA(vec2 p) { return vec4(0.0); }"),
                proptest::prelude::Just("vec4 bufferB(vec2 p) { return vec4(0.0); }"),
                proptest::prelude::Just("\r"),
            ], 0..24)
        ) {
            let text = format!(
                "#pragma tililix\n{}\nvec4 front(vec2 p, vec4 c) {{ return c; }}\n",
                lines.join("\n")
            );
            if let Ok(marked) = validate(text.clone().into_bytes()) {
                let program = assemble_tililix(ShaderDialect::Glsl430Core, &marked, TililixFunction::Front);
                let user = program.split_once("\n#line 1\n").expect("the line directive").1;
                proptest::prop_assert_eq!(user.matches('\n').count(), text.matches('\n').count());
                for (index, (got, original)) in user.split('\n').zip(text.split('\n')).enumerate() {
                    let number = index + 1;
                    let blanked = marked
                        .pragma_lines()
                        .iter()
                        .any(|&(first, last)| (first..=last).contains(&number));
                    proptest::prop_assert_eq!(got, if blanked { "" } else { original });
                }
            }
        }
    }

    use crate::shader::inputs::{
        TILILIX_CLOCK_PERIOD_US, TILILIX_PANE_MEMBERS, TILILIX_SHADER_MEMBERS,
    };

    /// (name, std140 offset) of each member of `block` in the prelude, from its GLSL types; an
    /// array is named without its subscript.
    fn std140_members(block: &str) -> Vec<(String, usize)> {
        let start = TILILIX_BLOCKS
            .find(&format!("uniform {block} {{"))
            .expect("the block");
        let mut offset = 0usize;
        TILILIX_BLOCKS[start..]
            .lines()
            .skip(1)
            .take_while(|line| line.trim() != "};")
            .map(|line| {
                let mut parts = line.split_whitespace();
                let (ty, name) = (parts.next().expect("a type"), parts.next().expect("a name"));
                let name = name.trim_end_matches(';');
                let (name, count) = match name.split_once('[') {
                    Some((name, count)) => {
                        let count: usize = count.trim_end_matches(']').parse().expect("a count");
                        (name, Some(count))
                    }
                    None => (name, None),
                };
                let size: usize = match ty {
                    "vec4" | "ivec4" | "uvec4" => 16,
                    "vec2" | "ivec2" => 8,
                    "float" | "int" | "uint" => 4,
                    other => panic!("unexpected type {other}"),
                };
                // std140: an array's elements are vec4-aligned with a vec4 stride.
                let (align, size) = match count {
                    Some(count) => (16, size.next_multiple_of(16) * count),
                    None => (size, size),
                };
                offset = offset.next_multiple_of(align);
                let member = (name.to_owned(), offset);
                offset += size;
                member
            })
            .collect()
    }

    #[test]
    fn tililix_prelude_blocks_match_the_member_tables() {
        let owned = |table: &[(&str, usize)]| -> Vec<(String, usize)> {
            table.iter().map(|&(n, o)| (n.to_owned(), o)).collect()
        };
        assert_eq!(std140_members("TililixPane"), owned(&TILILIX_PANE_MEMBERS));
        assert_eq!(
            std140_members("TililixShader"),
            owned(&TILILIX_SHADER_MEMBERS)
        );
        let period = format!(
            "#define TILILIX_CLOCK_PERIOD {:.1}\n",
            TILILIX_CLOCK_PERIOD_US as f64 / 1e6
        );
        assert!(CONSTANTS.contains(&period));
    }

    #[test]
    fn tililix_functions_set_and_names_round_trip() {
        let mut set = TililixFunctions::default();
        for f in [
            TililixFunction::Front,
            TililixFunction::BufferB,
            TililixFunction::BufferB,
        ] {
            set.insert(f);
        }
        assert_eq!(set, TililixFunctions(0b1_0000_0010));
        let names: Vec<&str> = TililixFunction::ALL.iter().map(|f| f.name()).collect();
        assert_eq!(
            names,
            [
                "bufferA",
                "bufferB",
                "bufferC",
                "bufferD",
                "moveLetter",
                "warp",
                "background",
                "cursor",
                "front"
            ]
        );
        for f in TililixFunction::ALL {
            assert_eq!(TililixFunction::from_name(f.name().as_bytes()), Some(f));
        }
        assert_eq!(TililixFunction::from_name(b"mainImage"), None);
        assert_eq!(TililixFunction::from_name(b"Background"), None);
    }

    #[test]
    fn tililix_functions_iterate_in_run_order() {
        assert_eq!(TililixFunctions::default().iter().count(), 0);
        let set = TililixFunctions(0b1_0010_0010);
        assert!(set.has(TililixFunction::Warp) && !set.has(TililixFunction::BufferA));
        assert_eq!(
            set.iter().collect::<Vec<_>>(),
            [
                TililixFunction::BufferB,
                TililixFunction::Warp,
                TililixFunction::Front
            ]
        );
        assert_eq!(
            TililixFunctions(0x1ff).iter().collect::<Vec<_>>(),
            TililixFunction::ALL
        );
    }

    #[test]
    fn tililix_cell_flags_hide_the_cause_bits() {
        assert!(
            HELPERS.contains("texel.g >> 24u, (texel.b >> 24u) & 31u);"),
            "flags keep the five flag bits only"
        );
        assert!(!HELPERS.contains("texel.b >> 24u);"));
    }

    #[test]
    fn tililix_prelude_cause_constants_match_cell_cause() {
        use crate::types::CellCause;
        assert!(CONSTANTS.contains("#define TILILIX_CAUSE_UNKNOWN 0u\n"));
        for (name, cause) in [
            ("WRITTEN", CellCause::Written),
            ("TYPED", CellCause::Typed),
            ("SCROLLED", CellCause::Scrolled),
            ("SWAP", CellCause::Swap),
            ("PASTED", CellCause::Pasted),
        ] {
            let line = format!("#define TILILIX_CAUSE_{name} {}u\n", cause as u32);
            assert!(CONSTANTS.contains(&line), "{line}");
        }
    }
}

#[cfg(all(test, feature = "test-egl"))]
mod gl_tests {
    use super::tests::fixtures;
    use super::{
        assemble_tililix, CONSTANTS, HELPERS, PASS_SIZE, PRIVATE_SAMPLERS, SAMPLERS,
        TILILIX_BLOCKS, TILILIX_PANE_BINDING, TILILIX_SHADER_BINDING,
    };
    use crate::gl::GlApi;
    use crate::shader::dialect::{
        extension_line, precision, version_line, CURSOR_STYLES, GLOBALS, TEXTURE2D,
    };
    use crate::shader::dialect::{pass_vertex, select_dialect, ShaderDialect};
    use crate::shader::inputs::{
        pane_block, FrameFacts, PaneInputs, TypedCells, TILILIX_SHADER_SIZE, TYPED_CELLS,
    };
    use crate::shader::library::GLOBALS_BINDING;
    use crate::shader::source::validate;
    use crate::shader::uniforms::STD140_SIZE;
    use crate::testing::{apis_under_test, Driver, EglHarness};

    /// The context's own dialect and the lowest of its API.
    fn dialects(h: &EglHarness, api: GlApi) -> Vec<ShaderDialect> {
        let caps = h.gl().caps();
        let lowest = match api {
            GlApi::Gl33Core => (3, 3),
            GlApi::Gles30 => (3, 0),
        };
        let mut out = vec![select_dialect(api, caps.version, &caps.shader_extensions)];
        let low = select_dialect(api, lowest, &caps.shader_extensions);
        if !out.contains(&low) {
            out.push(low);
        }
        out
    }

    /// Compiles and links `fragment` with the pass vertex shader; the driver's log on failure.
    fn build(h: &EglHarness, dialect: ShaderDialect, fragment: &str) -> Result<(), String> {
        let raw = h.gl().raw();
        let vs = raw
            .shader_start(glow::VERTEX_SHADER, &pass_vertex(dialect))
            .map_err(|e| format!("{e:?}"))?;
        let fs = raw
            .shader_start(glow::FRAGMENT_SHADER, fragment)
            .map_err(|e| format!("{e:?}"))?;
        let program = raw.program_start(vs, fs).map_err(|e| format!("{e:?}"))?;
        let result = if raw.program_linked(program) {
            Ok(())
        } else if !raw.shader_compiled(fs) {
            Err(raw.shader_log(fs))
        } else {
            Err(raw.program_log(program))
        };
        for shader in [vs, fs] {
            raw.program_detach(program, shader);
            raw.shader_delete(shader);
        }
        raw.program_delete(program);
        result
    }

    #[test]
    fn tililix_programs_compile_under_every_dialect() {
        let mut failures = Vec::new();
        for api in apis_under_test() {
            let h = EglHarness::new(api, Driver::Software).expect("surfaceless EGL context");
            for dialect in dialects(&h, api) {
                for (name, text, expect) in fixtures() {
                    let Ok(source) = validate(text.into_bytes()) else {
                        continue;
                    };
                    let Some(layout) = source.tililix().copied() else {
                        continue;
                    };
                    for function in layout.functions.iter() {
                        let built =
                            build(&h, dialect, &assemble_tililix(dialect, &source, function));
                        match (expect.as_str(), built) {
                            ("builds", Err(log)) => {
                                failures.push(format!("{name} {function:?} {dialect:?}: {log}"))
                            }
                            ("compile error", Ok(())) => {
                                failures.push(format!("{name} {function:?} {dialect:?}: compiled"))
                            }
                            _ => {}
                        }
                    }
                }
            }
        }
        assert!(failures.is_empty(), "{}", failures.join("\n"));
    }

    /// Per fragment (x, y): cell (x − 1, y − 1)'s age bits and cause, typed entry x − 1's age
    /// bits, and its cell + 1 packed as `col | row << 16`.
    const PROBE_MAIN: &str = "layout(location = 0) out uvec4 _probe;
void main() {
    ivec2 at = ivec2(gl_FragCoord.xy) - 1;
    ivec2 typed = tililixTypedCell(at.x) + 1;
    _probe = uvec4(floatBitsToUint(tililixCellAge(at)), tililixCellCause(at),
                   floatBitsToUint(tililixTypedAge(at.x)), uint(typed.x) | uint(typed.y) << 16u);
}
";

    /// `PROBE_MAIN` drawn over a `cols × rows` grid of `texels` (row 0 first) with `typed` at
    /// `now_us`: one `[u32; 4]` per fragment of the `(cols + 2) × (rows + 2)` target, bottom
    /// row first. Panics on a build or GL error.
    fn probe(
        h: &EglHarness,
        dialect: ShaderDialect,
        (cols, rows): (u32, u32),
        texels: &[[u32; 4]],
        typed: TypedCells,
        now_us: i64,
    ) -> Vec<[u32; 4]> {
        let gl = h.gl();
        let raw = gl.raw();
        let fragment = [
            version_line(dialect),
            extension_line(dialect),
            precision(dialect),
            GLOBALS,
            TILILIX_BLOCKS,
            CURSOR_STYLES,
            TEXTURE2D,
            CONSTANTS,
            SAMPLERS,
            PRIVATE_SAMPLERS,
            PASS_SIZE,
            HELPERS,
            PROBE_MAIN,
        ]
        .concat();
        let vs = raw
            .shader_start(glow::VERTEX_SHADER, &pass_vertex(dialect))
            .expect("vertex shader");
        let fs = raw
            .shader_start(glow::FRAGMENT_SHADER, &fragment)
            .expect("fragment shader");
        let program = raw.program_start(vs, fs).expect("program");
        assert!(
            raw.program_linked(program),
            "{dialect:?}: {}{}",
            raw.shader_log(fs),
            raw.program_log(program)
        );
        for shader in [vs, fs] {
            raw.program_detach(program, shader);
            raw.shader_delete(shader);
        }
        let bytes: Vec<u8> = texels
            .iter()
            .flatten()
            .flat_map(|word| word.to_ne_bytes())
            .collect();
        let grid = raw
            .texture_new_rgba32ui((cols, rows))
            .expect("grid texture");
        raw.texture_upload_rows_rgba32ui(grid, cols, 0, rows, &bytes)
            .expect("grid rows");
        let facts = FrameFacts {
            grid_size: (cols, rows),
            typed,
            ..FrameFacts::default()
        };
        let pane = pane_block(&PaneInputs::default(), &facts, now_us);
        let blocks: [(u32, &str, Vec<u8>); 3] = [
            (GLOBALS_BINDING, "Globals", vec![0; STD140_SIZE]),
            (TILILIX_PANE_BINDING, "TililixPane", pane.to_vec()),
            (
                TILILIX_SHADER_BINDING,
                "TililixShader",
                vec![0; TILILIX_SHADER_SIZE],
            ),
        ];
        let mut buffers = Vec::new();
        for (binding, name, data) in &blocks {
            raw.uniform_block_bind(program, name, *binding);
            let buffer = raw.uniform_buffer_new(data.len()).expect("uniform buffer");
            raw.uniform_buffer_write(buffer, data);
            raw.bind_uniform_buffer(*binding, Some(buffer));
            buffers.push((*binding, buffer));
        }
        let size = (cols + 2, rows + 2);
        let target = raw.texture_new_rgba32ui(size).expect("target texture");
        let framebuffer = raw.framebuffer_for(target).expect("framebuffer");
        raw.bind_framebuffer(Some(framebuffer));
        raw.viewport(size);
        raw.disable(glow::BLEND);
        raw.use_program(Some(program));
        raw.uniform_i32(raw.uniform_location(program, "tililixGrid").as_ref(), 4);
        raw.bind_texture_unit(4, grid);
        raw.bind_vertex_array(Some(gl.vao()));
        raw.draw_fullscreen_triangle();
        let out = raw.read_rgba32ui(size).expect("read back");
        raw.bind_vertex_array(None);
        raw.use_program(None);
        raw.bind_framebuffer(None);
        raw.framebuffer_delete(framebuffer);
        for texture in [grid, target] {
            raw.texture_delete(texture);
        }
        for (binding, buffer) in buffers {
            raw.bind_uniform_buffer(binding, None);
            raw.buffer_delete(buffer);
        }
        raw.program_delete(program);
        gl.check_error().expect("no GL error");
        out.as_chunks::<16>()
            .0
            .iter()
            .map(|t| {
                let w = |i: usize| u32::from_ne_bytes([t[i], t[i + 1], t[i + 2], t[i + 3]]);
                [w(0), w(4), w(8), w(12)]
            })
            .collect()
    }

    /// Texel word 2: a colour, the scheme-background flag and `stored` in bits 29–31.
    fn background(stored: u32) -> u32 {
        0x000A_0B0C | (16 | stored << 5) << 24
    }

    /// `a` within a millionth of `b`, relative above 1.
    fn close(a: f32, b: f32) -> bool {
        (a - b).abs() <= 1e-6 + b.abs() * 1e-6
    }

    /// One probed cell: its texel's (birth, stored cause) and the (age, cause) it must read.
    type ProbeCell = ((u32, u32), (f32, u32));

    /// Probes `cells` (birth, stored cause) laid out `cols` wide and checks every fragment
    /// against `want` (age, cause); off-grid fragments read (−1, unknown).
    fn check_cells(cols: u32, cells: &[ProbeCell]) {
        let rows = u32::try_from(cells.len()).expect("few cells") / cols;
        let texels: Vec<[u32; 4]> = cells
            .iter()
            .map(|&((birth, stored), _)| [u32::from('x'), 0, background(stored), birth])
            .collect();
        for api in apis_under_test() {
            let h = EglHarness::new(api, Driver::Software).expect("surfaceless EGL context");
            for dialect in dialects(&h, api) {
                let out = probe(
                    &h,
                    dialect,
                    (cols, rows),
                    &texels,
                    TypedCells::default(),
                    10_000_000,
                );
                let width = cols as i32 + 2;
                for y in 0..rows as i32 + 2 {
                    for x in 0..width {
                        let (col, row) = (x - 1, y - 1);
                        let inside =
                            (0..cols as i32).contains(&col) && (0..rows as i32).contains(&row);
                        let want = if inside {
                            cells[(row * cols as i32 + col) as usize].1
                        } else {
                            (-1.0, 0)
                        };
                        let got = out[(y * width + x) as usize];
                        let age = f32::from_bits(got[0]);
                        assert!(
                            close(age, want.0),
                            "{api:?} {dialect:?} cell ({col}, {row}): age {age}, want {}",
                            want.0
                        );
                        assert_eq!(
                            got[1], want.1,
                            "{api:?} {dialect:?} cell ({col}, {row}): cause"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn cell_age_helpers_read_births_and_causes_from_the_grid() {
        // Now: 10 000 ms. Stored cause = cause − 1; birth 0 = unknown.
        check_cells(
            3,
            &[
                ((9_500, 0), (0.5, 1)),
                ((0, 0), (-1.0, 0)),
                ((9_000, 4), (1.0, 5)),
                ((9_000, 1), (1.0, 2)),
                ((9_000, 2), (1.0, 3)),
                ((9_000, 3), (1.0, 4)),
            ],
        );
    }

    #[test]
    fn stored_causes_past_pasted_read_as_unknown() {
        let now_ms = 10_000u32;
        check_cells(
            5,
            &[
                ((9_000, 5), (-1.0, 0)),
                ((9_000, 6), (-1.0, 0)),
                ((9_000, 7), (-1.0, 0)),
                ((now_ms.wrapping_sub(1 << 31), 0), (-1.0, 0)),
                ((now_ms.wrapping_sub(0x7FFF_FFFF), 0), (2_147_483.6, 1)),
            ],
        );
    }

    #[test]
    fn typed_accessors_return_minus_one_out_of_range() {
        let mut cells = [[0u32; 3]; TYPED_CELLS];
        cells[0] = [2, 1, 9_900];
        cells[1] = [0, 0, 9_800];
        cells[2] = [5, 5, 5];
        let typed = TypedCells { count: 2, cells };
        // 18 columns: fragments x = 0..20 probe entries −1..=18.
        let texels = vec![[0u32; 4]; 18];
        for api in apis_under_test() {
            let h = EglHarness::new(api, Driver::Software).expect("surfaceless EGL context");
            for dialect in dialects(&h, api) {
                let out = probe(&h, dialect, (18, 1), &texels, typed, 10_000_000);
                for x in 0..20i32 {
                    let index = x - 1;
                    let got = out[(20 + x) as usize];
                    let (age, cell) = (f32::from_bits(got[2]), got[3]);
                    let want = match index {
                        0 => (0.1, 3 | 2 << 16),
                        1 => (0.2, 1 | 1 << 16),
                        _ => (-1.0, 0),
                    };
                    assert!(
                        close(age, want.0),
                        "{api:?} {dialect:?} entry {index}: age {age}"
                    );
                    assert_eq!(cell, want.1, "{api:?} {dialect:?} entry {index}: cell");
                }
            }
        }
    }
}
