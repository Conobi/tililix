//! The GLSL dialect a context compiles, Ghostty's shadertoy prefix adapted to it, the pass
//! vertex shader, and driver logs mapped back to the user's file and line.

use super::source::ShaderSource;
use crate::gl::GlApi;

/// The `#version` (and extensions) custom shaders compile under on one context.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ShaderDialect {
    /// `430 core`, desktop GL ≥ 4.3: every Ghostty shader compiles as on Ghostty.
    Glsl430Core,
    /// `330 core`, desktop GL 3.3–4.2; `pack420` enables C-style initialisers.
    Glsl330Core { pack420: bool },
    /// `310 es` or `320 es` (`version` ≤ 3.2); `implicit_conversions` enables int → float.
    Essl31 {
        version: (u32, u32),
        implicit_conversions: bool,
    },
    /// `300 es`: no implicit conversions, no C-style initialisers.
    Essl30,
}

/// Shader extensions of the context that pick the dialect and the compile path.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct ShaderExtensions {
    pub pack420: bool,
    pub implicit_conversions: bool,
    pub parallel_compile: bool,
}

/// Desktop ≥ 4.3 → `430 core`; desktop below → `330 core`; ES ≥ 3.1 → `310 es`/`320 es`
/// (newer ES versions compile as 3.2); ES 3.0 → `300 es`. `parallel_compile` plays no part.
pub fn select_dialect(
    api: GlApi,
    version: (u32, u32),
    extensions: &ShaderExtensions,
) -> ShaderDialect {
    match api {
        GlApi::Gl33Core if version >= (4, 3) => ShaderDialect::Glsl430Core,
        GlApi::Gl33Core => ShaderDialect::Glsl330Core {
            pack420: extensions.pack420,
        },
        GlApi::Gles30 if version >= (3, 1) => ShaderDialect::Essl31 {
            version: version.min((3, 2)),
            implicit_conversions: extensions.implicit_conversions,
        },
        GlApi::Gles30 => ShaderDialect::Essl30,
    }
}

const ES_PRECISION: &str =
    "precision highp float;\nprecision highp int;\nprecision highp sampler2D;\n";

/// Ghostty's `Globals` block, members verbatim; bound with `glUniformBlockBinding(…, 1)`
/// instead of `binding =`, which GLSL 330 and ES 3.0 lack.
pub(crate) const GLOBALS: &str = "layout(std140) uniform Globals {
    uniform vec3  iResolution;
    uniform float iTime;
    uniform float iTimeDelta;
    uniform float iFrameRate;
    uniform int   iFrame;
    uniform float iChannelTime[4];
    uniform vec3  iChannelResolution[4];
    uniform vec4  iMouse;
    uniform vec4  iDate;
    uniform float iSampleRate;
    uniform vec4  iCurrentCursor;
    uniform vec4  iPreviousCursor;
    uniform vec4  iCurrentCursorColor;
    uniform vec4  iPreviousCursorColor;
    uniform int   iCurrentCursorStyle;
    uniform int   iPreviousCursorStyle;
    uniform int   iCursorVisible;
    uniform float iTimeCursorChange;
    uniform float iTimeFocus;
    uniform int iFocus;
    uniform vec3  iPalette[256];
    uniform vec3  iBackgroundColor;
    uniform vec3  iForegroundColor;
    uniform vec3  iCursorColor;
    uniform vec3  iCursorText;
    uniform vec3  iSelectionForegroundColor;
    uniform vec3  iSelectionBackgroundColor;
};
";

/// Ghostty's cursor-style macros, shared by Ghostty and Tililix programs.
pub(crate) const CURSOR_STYLES: &str = "#define CURSORSTYLE_BLOCK        0
#define CURSORSTYLE_BLOCK_HOLLOW 1
#define CURSORSTYLE_BAR          2
#define CURSORSTYLE_UNDERLINE    3
#define CURSORSTYLE_LOCK         4
";

/// A Ghostty pass's `iChannel0` (unit 0, set by the caller) and output.
const CHANNEL_AND_OUTPUT: &str = "uniform sampler2D iChannel0;
layout(location = 0) out vec4 _fragColor;
";

/// Shadertoy's `texture2D` spelling, kept working.
pub(crate) const TEXTURE2D: &str = "#define texture2D texture\n";

/// GLSL ES cannot overload a built-in: a user `normalize` becomes `_tl_normalize`, and these
/// wrappers (defined before the macro, so they call the built-in) keep one-argument calls.
const NORMALIZE_WRAPPERS: &str = "float _tl_normalize(float v) { return normalize(v); }
vec2 _tl_normalize(vec2 v) { return normalize(v); }
vec3 _tl_normalize(vec3 v) { return normalize(v); }
vec4 _tl_normalize(vec4 v) { return normalize(v); }
#define normalize _tl_normalize
";

/// The entry point, then `#line 1` so driver logs count the user's lines.
const MAIN: &str = "void mainImage(out vec4 fragColor, in vec2 fragCoord);
void main() { mainImage(_fragColor, gl_FragCoord.xy); }
#line 1
";

/// The fullscreen triangle every pass draws (the final pass's vertex shader).
const FULLSCREEN: &str = include_str!("../gl/shaders/final.vert.glsl");

/// GLSL ES dialects need precision qualifiers and cannot overload built-ins.
fn is_es(dialect: ShaderDialect) -> bool {
    matches!(
        dialect,
        ShaderDialect::Essl31 { .. } | ShaderDialect::Essl30
    )
}

/// The `#version` line; both stages of a program share it (GLSL ES requires one version).
pub(crate) fn version_line(dialect: ShaderDialect) -> &'static str {
    match dialect {
        ShaderDialect::Glsl430Core => "#version 430 core\n",
        ShaderDialect::Glsl330Core { .. } => "#version 330 core\n",
        ShaderDialect::Essl31 { version, .. } if version >= (3, 2) => "#version 320 es\n",
        ShaderDialect::Essl31 { .. } => "#version 310 es\n",
        ShaderDialect::Essl30 => "#version 300 es\n",
    }
}

/// Default precisions, required by GLSL ES; empty on desktop GL.
pub(crate) fn precision(dialect: ShaderDialect) -> &'static str {
    if is_es(dialect) {
        ES_PRECISION
    } else {
        ""
    }
}

/// The extension line `dialect` enables (420pack, implicit conversions), or nothing.
pub(crate) fn extension_line(dialect: ShaderDialect) -> &'static str {
    match dialect {
        ShaderDialect::Glsl330Core { pack420: true } => {
            "#extension GL_ARB_shading_language_420pack : enable\n"
        }
        ShaderDialect::Essl31 {
            implicit_conversions: true,
            ..
        } => "#extension GL_EXT_shader_implicit_conversions : enable\n",
        _ => "",
    }
}

/// The `_tl_normalize` wrappers when `dialect` is ES and `source` defines `normalize`.
pub(crate) fn normalize_wrappers(dialect: ShaderDialect, source: &ShaderSource) -> &'static str {
    if is_es(dialect) && source.defines_normalize() {
        NORMALIZE_WRAPPERS
    } else {
        ""
    }
}

/// Ghostty's prefix adapted to `dialect`, `#line 1`, then the user text.
pub fn assemble_fragment(dialect: ShaderDialect, source: &ShaderSource) -> String {
    [
        version_line(dialect),
        extension_line(dialect),
        precision(dialect),
        GLOBALS,
        CURSOR_STYLES,
        CHANNEL_AND_OUTPUT,
        TEXTURE2D,
        normalize_wrappers(dialect, source),
        MAIN,
        source.text(),
    ]
    .concat()
}

/// The fullscreen-triangle vertex shader of a pass, in `dialect`.
pub fn pass_vertex(dialect: ShaderDialect) -> String {
    [version_line(dialect), precision(dialect), FULLSCREEN].concat()
}

/// Most bytes `map_info_log` returns, summed over its lines.
const MAX_LOG_BYTES: usize = 8 * 1024;

/// Driver log → `file:LINE: message` lines (Mesa `0:L(C):` and `ERROR: 0:L:` /
/// `WARNING: 0:L:` forms; other lines passed through, blank ones dropped), at most 8 KiB in
/// total: the line that overflows is cut at a character boundary and ends the list.
pub fn map_info_log(log: &str, file: &str) -> Vec<String> {
    let mut lines = Vec::new();
    let mut left = MAX_LOG_BYTES;
    for raw in log
        .lines()
        .map(str::trim_end)
        .filter(|l| !l.trim().is_empty())
    {
        let line = map_line(raw, file).unwrap_or_else(|| raw.to_owned());
        if line.len() > left {
            let mut cut = left;
            while !line.is_char_boundary(cut) {
                cut -= 1;
            }
            if cut > 0 {
                lines.push(line[..cut].to_owned());
            }
            break;
        }
        left -= line.len();
        lines.push(line);
    }
    lines
}

/// One log line in `file:LINE:` form; None when it is in neither Mesa form, and the caller
/// passes it through.
fn map_line(line: &str, file: &str) -> Option<String> {
    for (tag, severity) in [("ERROR: ", "error"), ("WARNING: ", "warning")] {
        if let Some(rest) = line.strip_prefix(tag) {
            let (string, rest) = rest.split_once(':')?;
            let (number, message) = rest.split_once(": ")?;
            return (digits(string) && digits(number))
                .then(|| format!("{file}:{number}: {severity}: {message}"));
        }
    }
    let (string, rest) = line.split_once(':')?;
    let (number, rest) = rest.split_once('(')?;
    let (column, message) = rest.split_once("): ")?;
    (digits(string) && digits(number) && digits(column))
        .then(|| format!("{file}:{number}: {message}"))
}

/// Non-empty and ASCII digits only (a source-string or line number).
fn digits(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit())
}

#[cfg(test)]
mod tests {
    use super::{
        assemble_fragment, extension_line, map_info_log, normalize_wrappers, pass_vertex,
        precision, select_dialect, version_line, ShaderDialect, ShaderExtensions, CURSOR_STYLES,
        GLOBALS, TEXTURE2D,
    };
    use crate::gl::GlApi;
    use crate::shader::source::{validate, ShaderSource};

    const ES: &str = "precision highp float;\nprecision highp int;\nprecision highp sampler2D;\n";
    const TAIL: &str = "#define CURSORSTYLE_BLOCK        0
#define CURSORSTYLE_BLOCK_HOLLOW 1
#define CURSORSTYLE_BAR          2
#define CURSORSTYLE_UNDERLINE    3
#define CURSORSTYLE_LOCK         4
uniform sampler2D iChannel0;
layout(location = 0) out vec4 _fragColor;
#define texture2D texture
";
    const WRAPPERS: &str = "float _tl_normalize(float v) { return normalize(v); }
vec2 _tl_normalize(vec2 v) { return normalize(v); }
vec3 _tl_normalize(vec3 v) { return normalize(v); }
vec4 _tl_normalize(vec4 v) { return normalize(v); }
#define normalize _tl_normalize
";
    const ENTRY: &str = "void mainImage(out vec4 fragColor, in vec2 fragCoord);
void main() { mainImage(_fragColor, gl_FragCoord.xy); }
#line 1
";
    const PLAIN: &str =
        "void mainImage(out vec4 c, in vec2 p) { c = texture(iChannel0, p / iResolution.xy); }\n";
    const DEFINES: &str = "vec2 normalize(vec2 v, float s) { return v * s; }\n\
        void mainImage(out vec4 c, in vec2 p) { c = vec4(normalize(p, 0.5), 0.0, 1.0); }\n";

    fn source(text: &str) -> ShaderSource {
        validate(text.as_bytes().to_vec()).expect("valid test source")
    }

    fn all_dialects() -> [ShaderDialect; 6] {
        [
            ShaderDialect::Glsl430Core,
            ShaderDialect::Glsl330Core { pack420: false },
            ShaderDialect::Glsl330Core { pack420: true },
            ShaderDialect::Essl31 {
                version: (3, 1),
                implicit_conversions: true,
            },
            ShaderDialect::Essl31 {
                version: (3, 2),
                implicit_conversions: false,
            },
            ShaderDialect::Essl30,
        ]
    }

    #[test]
    fn dialect_selection_follows_api_version_and_extensions() {
        let none = ShaderExtensions::default();
        let all = ShaderExtensions {
            pack420: true,
            implicit_conversions: true,
            parallel_compile: true,
        };
        let cases = [
            (GlApi::Gl33Core, (4, 6), all, ShaderDialect::Glsl430Core),
            (GlApi::Gl33Core, (4, 3), none, ShaderDialect::Glsl430Core),
            (
                GlApi::Gl33Core,
                (4, 2),
                all,
                ShaderDialect::Glsl330Core { pack420: true },
            ),
            (
                GlApi::Gl33Core,
                (3, 3),
                none,
                ShaderDialect::Glsl330Core { pack420: false },
            ),
            (
                GlApi::Gles30,
                (3, 2),
                all,
                ShaderDialect::Essl31 {
                    version: (3, 2),
                    implicit_conversions: true,
                },
            ),
            (
                GlApi::Gles30,
                (3, 1),
                none,
                ShaderDialect::Essl31 {
                    version: (3, 1),
                    implicit_conversions: false,
                },
            ),
            (
                GlApi::Gles30,
                (3, 5),
                all,
                ShaderDialect::Essl31 {
                    version: (3, 2),
                    implicit_conversions: true,
                },
            ),
            (GlApi::Gles30, (3, 0), all, ShaderDialect::Essl30),
        ];
        for (api, version, extensions, expected) in cases {
            assert_eq!(
                select_dialect(api, version, &extensions),
                expected,
                "{api:?} {version:?}"
            );
        }
    }

    #[test]
    fn dialect_prefix_is_exact_per_dialect() {
        let user = source(PLAIN);
        let heads = [
            "#version 430 core\n".to_owned(),
            "#version 330 core\n".to_owned(),
            "#version 330 core\n#extension GL_ARB_shading_language_420pack : enable\n".to_owned(),
            format!(
                "#version 310 es\n#extension GL_EXT_shader_implicit_conversions : enable\n{ES}"
            ),
            format!("#version 320 es\n{ES}"),
            format!("#version 300 es\n{ES}"),
        ];
        for (dialect, head) in all_dialects().into_iter().zip(heads) {
            let expected = format!("{head}{GLOBALS}{TAIL}{ENTRY}{PLAIN}");
            assert_eq!(assemble_fragment(dialect, &user), expected, "{dialect:?}");
        }
    }

    #[test]
    fn dialect_pieces_rebuild_the_ghostty_prefix() {
        let user = source(DEFINES);
        for dialect in all_dialects() {
            let head = [
                version_line(dialect),
                extension_line(dialect),
                precision(dialect),
            ]
            .concat();
            let text = assemble_fragment(dialect, &user);
            assert!(
                text.starts_with(&format!("{head}{GLOBALS}{CURSOR_STYLES}")),
                "{dialect:?}"
            );
            let tail = format!("{TEXTURE2D}{}{ENTRY}", normalize_wrappers(dialect, &user));
            assert!(text.contains(&tail), "{dialect:?}");
        }
    }

    #[test]
    fn dialect_normalize_wrapper_only_on_es_with_a_definition() {
        let defines = source(DEFINES);
        let calls =
            source("void mainImage(out vec4 c, in vec2 p) { c = vec4(normalize(p), 0.0, 1.0); }\n");
        for dialect in all_dialects() {
            let es = matches!(
                dialect,
                ShaderDialect::Essl31 { .. } | ShaderDialect::Essl30
            );
            let with = assemble_fragment(dialect, &defines);
            assert_eq!(with.contains(WRAPPERS), es, "{dialect:?}");
            assert!(!assemble_fragment(dialect, &calls).contains("_tl_normalize"));
            if es {
                let wrappers = with.find(WRAPPERS).expect("wrappers");
                let entry = with.find(ENTRY).expect("entry");
                assert!(with.find(TAIL).expect("declarations") < wrappers && wrappers < entry);
            }
        }
    }

    #[test]
    fn dialect_line_directive_directly_precedes_the_user_text() {
        let user = source(DEFINES);
        for dialect in all_dialects() {
            let text = assemble_fragment(dialect, &user);
            assert!(
                text.ends_with(&format!("\n#line 1\n{DEFINES}")),
                "{dialect:?}"
            );
            assert_eq!(text.matches("#line").count(), 1);
            assert!(text.starts_with("#version "));
        }
    }

    #[test]
    fn dialect_globals_block_matches_ghostty() {
        let ghostty =
            include_str!("../../../tililix-vt/ghostty/src/renderer/shaders/shadertoy_prefix.glsl");
        let members = |text: &str| -> Vec<String> {
            text.lines()
                .map(str::trim)
                .skip_while(|line| !line.ends_with("uniform Globals {"))
                .skip(1)
                .take_while(|line| *line != "};")
                .map(str::to_owned)
                .collect()
        };
        assert_eq!(members(GLOBALS), members(ghostty));
        assert_eq!(members(GLOBALS).len(), 27);
        let defines = |text: &str| -> Vec<String> {
            text.lines()
                .filter(|line| line.starts_with("#define CURSORSTYLE_"))
                .map(str::to_owned)
                .collect()
        };
        let ours = assemble_fragment(ShaderDialect::Glsl430Core, &source(PLAIN));
        assert_eq!(defines(&ours), defines(ghostty));
        assert_eq!(defines(&ours).len(), 5);
    }

    #[test]
    fn dialect_pass_vertex_matches_the_fragment_version() {
        let user = source(PLAIN);
        for dialect in all_dialects() {
            let vertex = pass_vertex(dialect);
            let fragment = assemble_fragment(dialect, &user);
            assert_eq!(
                vertex.lines().next(),
                fragment.lines().next(),
                "{dialect:?}"
            );
            assert!(vertex.contains("gl_VertexID"));
            assert!(!vertex.contains("#extension"));
        }
        assert_eq!(
            pass_vertex(ShaderDialect::Essl30),
            format!(
                "#version 300 es\n{ES}{}",
                include_str!("../gl/shaders/final.vert.glsl")
            )
        );
        assert_eq!(
            pass_vertex(ShaderDialect::Glsl430Core),
            format!(
                "#version 430 core\n{}",
                include_str!("../gl/shaders/final.vert.glsl")
            )
        );
    }

    #[test]
    fn map_info_log_maps_mesa_lines() {
        let log = "0:12(7): error: initializer of type vec2 cannot be assigned to variable of type vec3\n\
                   0:7(20): error: initializer of global variable `TRAIL_COLOR' must be a constant expression\n";
        assert_eq!(
            map_info_log(log, "crt.glsl"),
            [
                "crt.glsl:12: error: initializer of type vec2 cannot be assigned to variable of type vec3",
                "crt.glsl:7: error: initializer of global variable `TRAIL_COLOR' must be a constant expression",
            ]
        );
    }

    #[test]
    fn map_info_log_maps_error_and_warning_tags() {
        let log =
            "ERROR: 0:48: 'foo' : undeclared identifier\nWARNING: 0:3: extension not supported\n";
        assert_eq!(
            map_info_log(log, "vhs.glsl"),
            [
                "vhs.glsl:48: error: 'foo' : undeclared identifier",
                "vhs.glsl:3: warning: extension not supported",
            ]
        );
    }

    #[test]
    fn map_info_log_passes_other_lines_through() {
        let log = "error: unresolved reference to function `mainImage'\n\n   \n\
                   0(12) : error C0000: syntax error\nERROR: x:12: odd\n0:ab(1): error: odd\n";
        assert_eq!(
            map_info_log(log, "a.glsl"),
            [
                "error: unresolved reference to function `mainImage'",
                "0(12) : error C0000: syntax error",
                "ERROR: x:12: odd",
                "0:ab(1): error: odd",
            ]
        );
    }

    #[test]
    fn map_info_log_caps_output_at_8_kib() {
        let log = "0:1(1): error: x\n".repeat(2000);
        let lines = map_info_log(&log, "f.glsl");
        assert_eq!(lines.iter().map(String::len).sum::<usize>(), 8192);
        assert_eq!(lines.len(), 456);
        assert_eq!(lines[0], "f.glsl:1: error: x");
        assert_eq!(lines[455], "f.");
        let wide = format!("0:1(1): error: {}\n0:2(1): error: y\n", "é".repeat(5000));
        let lines = map_info_log(&wide, "f.glsl");
        assert_eq!(lines.len(), 1);
        assert!(
            (8191..=8192).contains(&lines[0].len()),
            "{}",
            lines[0].len()
        );
    }
}
