//! The cell-age example shaders: each declares its cell-age pragma, reads ages and builds
//! under every dialect. How they look is judged in the running app.

#[path = "gl_runner/fixture.rs"]
mod fixture;
mod font_common;
mod golden_common;
#[path = "gl_runner/shaded.rs"]
mod shaded;

use std::path::PathBuf;

use shaded::{dialect_caps, load, settle_shader};
use tililix_render::shader::library::{ShaderLibrary, ShaderStatus};
use tililix_render::testing::{apis_under_test, Driver, EglHarness};
use tililix_render::types::CellCause;

/// The example shader `name` of `data/shaders`.
fn example(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../data/shaders")
        .join(name)
}

/// `name` declares `cell-age` with `settle_ms` for exactly `causes`, reads ages, and builds
/// under every dialect.
fn check(name: &str, settle_ms: u32, causes: &[CellCause]) {
    let source = load(&example(name));
    let layout = source.tililix().expect("a Tililix shader");
    assert!(layout.uses_age, "{name} reads ages");
    let declared = layout.cell_age.expect("a cell-age pragma");
    assert_eq!(declared.settle_ms, settle_ms, "{name}");
    for cause in [
        CellCause::Written,
        CellCause::Typed,
        CellCause::Scrolled,
        CellCause::Swap,
        CellCause::Pasted,
    ] {
        assert_eq!(
            declared.causes.contains(cause),
            causes.contains(&cause),
            "{name}: {cause:?}"
        );
    }
    for api in apis_under_test() {
        let h = EglHarness::new(api, Driver::Software).expect("surfaceless EGL context");
        for caps in dialect_caps(api, h.gl().caps()) {
            let mut lib = ShaderLibrary::new(&caps);
            let id = lib.request(h.gl(), &source);
            let status = settle_shader(&mut lib, h.gl(), id);
            assert!(
                matches!(status, ShaderStatus::Ready),
                "{name} {api:?} {:?}: {status:?}",
                caps.version
            );
        }
    }
}

#[test]
fn typewriter_declares_its_causes_and_builds_under_every_dialect() {
    check(
        "typewriter.glsl",
        150,
        &[CellCause::Written, CellCause::Pasted, CellCause::Swap],
    );
}

#[test]
fn glitch_in_declares_its_causes_and_builds_under_every_dialect() {
    check(
        "glitch-in.glsl",
        350,
        &[CellCause::Written, CellCause::Scrolled],
    );
}

#[test]
fn typed_sparks_declares_its_causes_and_builds_under_every_dialect() {
    check("typed-sparks.glsl", 800, &[CellCause::Typed]);
}

#[test]
fn typed_flowers_declares_its_causes_and_builds_under_every_dialect() {
    check("typed-flowers.glsl", 1_100, &[CellCause::Typed]);
}
