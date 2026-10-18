//! The fractal-worlds example shader builds under every dialect, with its two buffers: a
//! small 32-bit memory and the 512 x 512 block picture.

#[path = "gl_runner/fixture.rs"]
mod fixture;
mod font_common;
mod golden_common;
#[path = "gl_runner/shaded.rs"]
mod shaded;

use std::path::PathBuf;

use shaded::{dialect_caps, load, settle_shader};
use tililix_render::shader::library::{FailureKind, ShaderLibrary, ShaderStatus};
use tililix_render::shader::tililix::{BufferPrecision, BufferSize, BufferSpec, TililixFunction};
use tililix_render::testing::{apis_under_test, Driver, EglHarness};

fn shader_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../data/shaders/fractal-worlds.glsl")
}

#[test]
fn fractal_worlds_builds_under_every_dialect() {
    let source = load(&shader_path());
    let layout = source.tililix().expect("a Tililix shader");
    for f in [
        TililixFunction::BufferA,
        TililixFunction::BufferB,
        TililixFunction::Background,
    ] {
        assert!(layout.functions.has(f), "{f:?} missing");
    }
    assert_eq!(
        layout.buffers[0],
        Some(BufferSpec {
            size: BufferSize::Fixed {
                width: 13,
                height: 1
            },
            precision: BufferPrecision::Full,
        })
    );
    assert_eq!(
        layout.buffers[1],
        Some(BufferSpec {
            size: BufferSize::Fixed {
                width: 512,
                height: 512
            },
            precision: BufferPrecision::Half,
        })
    );
    for api in apis_under_test() {
        let h = EglHarness::new(api, Driver::Software).expect("surfaceless EGL context");
        for caps in dialect_caps(api, h.gl().caps()) {
            let mut lib = ShaderLibrary::new(&caps);
            let id = lib.request(h.gl(), &source);
            match settle_shader(&mut lib, h.gl(), id) {
                ShaderStatus::Ready => assert!(caps.float_targets, "{api:?} {:?}", caps.version),
                ShaderStatus::Failed(f) if f.kind == FailureKind::NeedsFloatBuffers => {
                    assert!(!caps.float_targets, "{api:?} {:?}", caps.version);
                }
                other => panic!("{api:?} {:?}: {other:?}", caps.version),
            }
        }
    }
}
