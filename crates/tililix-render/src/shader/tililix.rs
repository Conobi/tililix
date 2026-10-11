//! Tililix shaders: a marked file's layout (its functions, its buffers, whether it reads the
//! cell grid) and the GLSL program of each function: a prelude (uniform blocks, samplers, cell
//! helpers) and a wrapper `main()` around the author's function.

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

#[cfg(test)]
mod tests {
    use super::*;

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
