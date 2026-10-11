//! The four GL programs, built once per `Gl` from `shaders/` with the API's `#version` prefix:
//! uniform locations looked up once, samplers bound to fixed texture units.

use crate::ffi::epoxy_gl::RawGl;
use crate::types::GlError;

use super::{shader_prefix, GlApi};

/// sRGB helpers and luminance, prepended to every stage.
const COMMON: &str = include_str!("shaders/common.glsl");
/// Clip-space mapping and quad corners, prepended to vertex stages.
const VERTEX_COMMON: &str = include_str!("shaders/vertex_common.glsl");

/// One program's sources, the uniforms it looks up, and sampler → texture unit.
struct ProgramDesc {
    name: &'static str,
    vertex: &'static str,
    fragment: &'static str,
    uniforms: &'static [&'static str],
    samplers: &'static [(&'static str, i32)],
}

const BG: ProgramDesc = ProgramDesc {
    name: "background",
    vertex: include_str!("shaders/bg.vert.glsl"),
    fragment: include_str!("shaders/bg.frag.glsl"),
    uniforms: &["u_viewport", "u_flip_y", "u_grid_origin", "u_cell"],
    samplers: &[],
};

const GLYPH: ProgramDesc = ProgramDesc {
    name: "glyph",
    vertex: include_str!("shaders/glyph.vert.glsl"),
    fragment: include_str!("shaders/glyph.frag.glsl"),
    uniforms: &["u_viewport", "u_flip_y", "u_grid_origin", "u_moves"],
    samplers: &[("u_atlas_r8", 0), ("u_atlas_rgba", 1), ("u_shift", 2)],
};

const IMAGE: ProgramDesc = ProgramDesc {
    name: "image",
    vertex: include_str!("shaders/image.vert.glsl"),
    fragment: include_str!("shaders/image.frag.glsl"),
    uniforms: &[
        "u_viewport",
        "u_flip_y",
        "u_grid_origin",
        "u_dest",
        "u_src",
        "u_image_size",
    ],
    samplers: &[("u_image", 0)],
};

const FINAL: ProgramDesc = ProgramDesc {
    name: "final",
    vertex: include_str!("shaders/final.vert.glsl"),
    fragment: include_str!("shaders/final.frag.glsl"),
    uniforms: &[],
    samplers: &[("u_scene", 0)],
};

/// A linked program and the uniform locations listed in its description.
pub(crate) struct Program {
    pub(crate) id: glow::NativeProgram,
    uniforms: Vec<(&'static str, Option<glow::NativeUniformLocation>)>,
}

impl Program {
    /// Location of `name`; None when the compiler dropped it or its description does not list it
    /// (setting a None location is a GL no-op).
    pub(crate) fn uniform(&self, name: &str) -> Option<&glow::NativeUniformLocation> {
        self.uniforms
            .iter()
            .find(|(listed, _)| *listed == name)
            .and_then(|(_, location)| location.as_ref())
    }
}

/// Every program the painter uses.
pub(crate) struct Programs {
    pub(crate) bg: Program,
    pub(crate) glyph: Program,
    pub(crate) image: Program,
    pub(crate) finish: Program,
}

impl Programs {
    /// Compiles and links the four programs; the first failure is `Shader` naming the program.
    pub(crate) fn build(raw: &RawGl, api: GlApi) -> Result<Programs, GlError> {
        Ok(Programs {
            bg: build_one(raw, api, &BG)?,
            glyph: build_one(raw, api, &GLYPH)?,
            image: build_one(raw, api, &IMAGE)?,
            finish: build_one(raw, api, &FINAL)?,
        })
    }
}

/// `#version` prefix + shared code + body; bundled sources never declare their own `#version`.
pub(crate) fn assemble(api: GlApi, shared: &[&str], body: &str) -> String {
    let mut source = String::from(shader_prefix(api));
    for part in shared {
        source.push_str(part);
        source.push('\n');
    }
    source.push_str(body);
    source
}

/// Builds `desc`, looks up its uniforms and binds its samplers to their units.
fn build_one(raw: &RawGl, api: GlApi, desc: &ProgramDesc) -> Result<Program, GlError> {
    let vertex = assemble(api, &[COMMON, VERTEX_COMMON], desc.vertex);
    let fragment = assemble(api, &[COMMON], desc.fragment);
    let id = raw
        .program_new(&vertex, &fragment)
        .map_err(|err| match err {
            GlError::Shader(log) => GlError::Shader(format!("{} program, {log}", desc.name)),
            other => other,
        })?;
    let uniforms = desc
        .uniforms
        .iter()
        .map(|name| (*name, raw.uniform_location(id, name)))
        .collect();
    raw.use_program(Some(id));
    for (name, unit) in desc.samplers {
        raw.uniform_i32(raw.uniform_location(id, name).as_ref(), *unit);
    }
    raw.use_program(None);
    Ok(Program { id, uniforms })
}

#[cfg(test)]
mod tests {
    use super::{assemble, BG, COMMON, FINAL, GLYPH, IMAGE, VERTEX_COMMON};
    use crate::gl::GlApi;

    #[test]
    fn assemble_puts_the_prefix_then_shared_code_then_the_body() {
        let source = assemble(GlApi::Gles30, &["// shared\n"], "void main() {}\n");
        assert!(
            source.starts_with("#version 300 es\nprecision highp float;"),
            "{source}"
        );
        let shared = source.find("// shared").expect("shared code present");
        let body = source.find("void main").expect("body present");
        assert!(shared < body, "{source}");
    }

    #[test]
    fn no_bundled_source_declares_a_version() {
        for text in [COMMON, VERTEX_COMMON] {
            assert!(!text.contains("#version"));
        }
        for desc in [&BG, &GLYPH, &IMAGE, &FINAL] {
            assert!(!desc.vertex.contains("#version"), "{}", desc.name);
            assert!(!desc.fragment.contains("#version"), "{}", desc.name);
        }
    }

    #[test]
    fn the_glyph_stage_reads_its_anchor_cell_and_the_shift() {
        assert!(GLYPH
            .vertex
            .contains("layout(location = 5) in uvec2 a_cell;"));
        assert!(GLYPH.vertex.contains("uniform sampler2D u_shift;"));
        assert!(GLYPH.uniforms.contains(&"u_moves"));
        assert!(GLYPH.samplers.contains(&("u_shift", 2)));
    }
}

#[cfg(all(test, feature = "test-egl"))]
mod gl_tests {
    use crate::testing::{apis_under_test, Driver, EglHarness};
    use crate::types::GlError;

    #[test]
    fn a_broken_shader_reports_its_stage_and_log() {
        for api in apis_under_test() {
            let h = EglHarness::new(api, Driver::Software).expect("surfaceless EGL context");
            let vertex = super::assemble(api, &[], "void main() { gl_Position = vec4(0.0); }\n");
            let fragment = super::assemble(api, &[], "void main() { this is not glsl; }\n");
            match h.gl().raw().program_new(&vertex, &fragment) {
                Err(GlError::Shader(log)) => {
                    assert!(log.starts_with("fragment:"), "{api:?}: {log}")
                }
                Err(other) => panic!("{api:?}: {other:?}"),
                Ok(_) => panic!("{api:?}: a broken shader must not link"),
            }
        }
    }
}
