//! Every Tililix fixture under `tests/shaders/tililix/` meets the expectation on its first line
//! (`// expect: builds`, `// expect: invalid: <message>`, `// expect: compile error`) under the
//! context's own dialect and its API's lowest one; and the library holds a Tililix shader as
//! one program per function.

#[path = "gl_runner/fixture.rs"]
mod fixture;
mod font_common;
mod golden_common;
#[path = "gl_runner/shaded.rs"]
mod shaded;

use std::path::PathBuf;
use std::sync::Arc;

use shaded::{dialect_caps, inline, settle_shader};
use tililix_render::shader::library::{
    FailureKind, ShaderFailure, ShaderLibrary, ShaderStatus, StackProgram,
};
use tililix_render::shader::source::validate;
use tililix_render::shader::tililix::TililixFunction;
use tililix_render::testing::{apis_under_test, Driver, EglHarness};

/// What a fixture's first line promises.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Expect {
    Builds,
    /// `validate` refuses it with exactly this message.
    Invalid(String),
    CompileError,
}

/// The promise on the first line of `text`; None without one.
fn expectation(text: &str) -> Option<Expect> {
    let rest = text.lines().next()?.strip_prefix("// expect:")?.trim();
    match rest {
        "builds" => Some(Expect::Builds),
        "compile error" => Some(Expect::CompileError),
        _ => rest
            .strip_prefix("invalid:")
            .map(|message| Expect::Invalid(message.trim().to_owned())),
    }
}

/// `tests/shaders/tililix/*.glsl` (name, bytes), sorted by name.
fn fixtures() -> Vec<(String, Vec<u8>)> {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/shaders/tililix");
    let entries = std::fs::read_dir(&dir).unwrap_or_else(|e| panic!("{}: {e}", dir.display()));
    let mut found: Vec<(String, Vec<u8>)> = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "glsl"))
        .map(|path| {
            let name = path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            let bytes = std::fs::read(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
            (name, bytes)
        })
        .collect();
    found.sort();
    found
}

#[test]
fn every_fixture_meets_the_expectation_on_its_first_line() {
    let fixtures = fixtures();
    assert!(!fixtures.is_empty(), "no Tililix fixtures");
    let mut mismatches = Vec::new();
    for api in apis_under_test() {
        let h = EglHarness::new(api, Driver::Software).expect("surfaceless EGL context");
        for caps in dialect_caps(api, h.gl().caps()) {
            let mut lib = ShaderLibrary::new(&caps);
            for (name, bytes) in &fixtures {
                let at = format!("{name} under {api:?} {:?}", caps.version);
                let Some(expect) = expectation(&String::from_utf8_lossy(bytes)) else {
                    mismatches.push(format!("{name}: no `// expect:` first line"));
                    continue;
                };
                let got = match validate(bytes.clone()) {
                    Err(err) => Expect::Invalid(err.to_string()),
                    Ok(source) => {
                        let id = lib.request(h.gl(), &Arc::new(source));
                        match settle_shader(&mut lib, h.gl(), id) {
                            ShaderStatus::Ready => Expect::Builds,
                            ShaderStatus::Failed(ShaderFailure {
                                kind: FailureKind::Compile,
                                ..
                            }) => Expect::CompileError,
                            other => {
                                mismatches.push(format!("{at}: {other:?}"));
                                continue;
                            }
                        }
                    }
                };
                if got != expect {
                    mismatches.push(format!("{at}: expected {expect:?}, got {got:?}"));
                }
            }
        }
    }
    assert!(mismatches.is_empty(), "{}", mismatches.join("\n"));
}

/// Buffer A, `background()` and `front()`.
const THREE_FUNCTIONS: &str = "#pragma tililix
vec4 bufferA(vec2 fragCoord) { return vec4(0.0); }
vec4 background(vec2 fragCoord, vec4 picture) { return picture; }
vec4 front(vec2 fragCoord, vec4 picture) { return picture; }
";

#[test]
fn a_tililix_shader_links_one_program_per_function() {
    for api in apis_under_test() {
        let h = EglHarness::new(api, Driver::Software).expect("surfaceless EGL context");
        let mut lib = ShaderLibrary::new(h.gl().caps());
        let id = lib.request(h.gl(), &inline(THREE_FUNCTIONS));
        assert_eq!(
            settle_shader(&mut lib, h.gl(), id),
            ShaderStatus::Ready,
            "{api:?}"
        );
        assert_eq!(lib.live_programs(), 3, "{api:?}");
        let Some(StackProgram::Tililix(program)) = lib.program(id) else {
            panic!("{api:?}: a Tililix program");
        };
        let functions = program.layout().functions;
        for function in [
            TililixFunction::BufferA,
            TililixFunction::Background,
            TililixFunction::Front,
        ] {
            assert!(functions.has(function), "{api:?}: {function:?}");
        }
        assert!(!functions.has(TililixFunction::Cursor));
        lib.release(h.gl(), id);
        assert_eq!(lib.live_programs(), 0, "{api:?}");
        h.gl().check_error().expect("no GL error");
    }
}

#[test]
fn a_broken_composite_fails_a_linked_tililix_shader_as_composite() {
    for api in apis_under_test() {
        let h = EglHarness::new(api, Driver::Software).expect("surfaceless EGL context");
        h.gl().break_composite();
        let mut lib = ShaderLibrary::new(h.gl().caps());
        let id = lib.request(h.gl(), &inline(THREE_FUNCTIONS));
        assert!(
            matches!(
                settle_shader(&mut lib, h.gl(), id),
                ShaderStatus::Failed(ShaderFailure {
                    kind: FailureKind::Composite,
                    ..
                })
            ),
            "{api:?}"
        );
        assert!(lib.program(id).is_none(), "{api:?}");
    }
}
