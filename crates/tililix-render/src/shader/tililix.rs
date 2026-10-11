//! Tililix shaders: a marked file's layout (its functions, its buffers, whether it reads the
//! cell grid) and the GLSL program of each function: a prelude (uniform blocks, samplers, cell
//! helpers) and a wrapper `main()` around the author's function.

use super::dialect::{
    extension_line, normalize_wrappers, precision, version_line, ShaderDialect, CURSOR_STYLES,
    GLOBALS, TEXTURE2D,
};
use super::source::ShaderSource;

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
    /// The cell area in device px; cleared when that pixel size changes.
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

/// What `validate` found in a file with the marker. Invariants: `buffers[i]` is `Some`
/// exactly when `functions` has buffer i (A = 0), and `functions` holds at least one of
/// `moveLetter`, `warp`, `background`, `cursor`, `front`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TililixLayout {
    pub functions: TililixFunctions,
    pub buffers: [Option<BufferSpec>; 4],
    pub uses_grid: bool,
}

/// Largest side of a fixed-size buffer, texels.
pub const MAX_BUFFER_SIDE: u32 = 512;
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
};
layout(std140) uniform TililixShader {
    ivec4 tililixBufferFrame;
    float tililixLoadTime;
};
";

/// The prelude's constants: clock period, grid style and flag bits, edges, output rates,
/// mouse buttons.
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
";

/// Samplers of every Tililix program, units 0–4 by declaration order.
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
/// positions are y up from the cell area's bottom-left.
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
    return TililixCell(texel.r, _tl_rgb(texel.g), _tl_rgb(texel.b), texel.g >> 24u, texel.b >> 24u);
}
ivec2 tililixCellAt(vec2 fragCoord) {
    return ivec2(floor(vec2(fragCoord.x, iResolution.y - fragCoord.y) / tililixCellSize));
}
vec4 tililixCellRect(ivec2 cell) {
    return vec4(float(cell.x) * tililixCellSize.x,
                iResolution.y - float(cell.y + 1) * tililixCellSize.y, tililixCellSize);
}
bool tililixCellIs(TililixCell c, uint flag) { return (c.flags & flag) != 0u; }
bool tililixCellStyled(TililixCell c, uint style) { return (c.style & style) != 0u; }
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

/// `text` with each physical line inside `lines` (first, last; 1-based) emptied, newlines
/// kept, so line numbers do not move.
fn blank_lines(text: &str, lines: &[(usize, usize)]) -> String {
    let mut out = String::with_capacity(text.len());
    for (index, line) in text.split_inclusive('\n').enumerate() {
        let number = index + 1;
        if lines
            .iter()
            .any(|&(first, last)| (first..=last).contains(&number))
        {
            if line.ends_with('\n') {
                out.push('\n');
            }
        } else {
            out.push_str(line);
        }
    }
    out
}

/// One function's fragment program text: the dialect head, Ghostty's `Globals`, both Tililix
/// blocks, the prelude, the samplers of the file's buffers, the ES `normalize` wrappers when
/// needed, the wrapper `main()`, `#line 1`, then the user text with every `#pragma tililix…`
/// line emptied. Pre: `source.tililix()` has `function` (else the program fails to link).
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

    /// (name, std140 offset) of each member of `block` in the prelude, from its GLSL types.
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
                let size = match ty {
                    "vec4" | "ivec4" => 16,
                    "vec2" | "ivec2" => 8,
                    "float" | "int" | "uint" => 4,
                    other => panic!("unexpected type {other}"),
                };
                offset = offset.next_multiple_of(size);
                let member = (name.trim_end_matches(';').to_owned(), offset);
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
}
