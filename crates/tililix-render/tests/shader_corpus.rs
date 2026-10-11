//! Every corpus file builds or fails exactly as expected under 430 core, 330 core + 420pack,
//! 310+ es + implicit conversions and 300 es; real driver logs map to the user's line numbers;
//! rejected files never reach the compiler.

#[path = "gl_runner/fixture.rs"]
mod fixture;
mod font_common;
mod golden_common;
#[path = "gl_runner/shaded.rs"]
mod shaded;

use std::path::PathBuf;

use shaded::ChainStatus;
use shaded::{at_version, corpus_path, ghostty_path, load, settle};
use tililix_render::gl::{GlApi, GlCaps};
use tililix_render::shader::dialect::{map_info_log, select_dialect, ShaderDialect};
use tililix_render::shader::library::ShaderLibrary;
use tililix_render::shader::source::{validate, SourceError};
use tililix_render::testing::{apis_under_test, Driver, EglHarness};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Expect {
    Builds,
    Fails,
}
use Expect::{Builds, Fails};

#[derive(Clone, Copy)]
enum Origin {
    Corpus,
    Ghostty,
}

const COLUMNS: [&str; 4] = ["430 core", "330 core + 420pack", "310+ es + ext", "300 es"];

/// File, where it lives, outcome per column of `COLUMNS`.
const TABLE: &[(&str, Origin, [Expect; 4])] = &[
    ("rectangle_boom_cursor.glsl", Origin::Corpus, [Builds; 4]),
    ("ripple_cursor.glsl", Origin::Corpus, [Builds; 4]),
    ("ripple_rectangle_cursor.glsl", Origin::Corpus, [Builds; 4]),
    ("sonic_boom_cursor.glsl", Origin::Corpus, [Builds; 4]),
    (
        "cursor_sweep.glsl",
        Origin::Corpus,
        [Builds, Builds, Fails, Fails],
    ),
    (
        "cursor_tail.glsl",
        Origin::Corpus,
        [Builds, Builds, Fails, Fails],
    ),
    (
        "cursor_warp.glsl",
        Origin::Corpus,
        [Builds, Builds, Fails, Fails],
    ),
    ("crt.glsl", Origin::Corpus, [Builds; 4]),
    ("vhs.glsl", Origin::Corpus, [Builds, Builds, Builds, Fails]),
    (
        "c_style_init.glsl",
        Origin::Corpus,
        [Builds, Builds, Fails, Fails],
    ),
    (
        "implicit_conv.glsl",
        Origin::Corpus,
        [Builds, Builds, Builds, Fails],
    ),
    ("two_pass_a.glsl", Origin::Corpus, [Builds; 4]),
    ("two_pass_b.glsl", Origin::Corpus, [Builds; 4]),
    ("cursor_probe.glsl", Origin::Corpus, [Builds; 4]),
    ("uniform_probe.glsl", Origin::Corpus, [Builds; 4]),
    ("test_shadertoy_crt.glsl", Origin::Ghostty, [Builds; 4]),
    ("test_shadertoy_focus.glsl", Origin::Ghostty, [Builds; 4]),
    ("test_shadertoy_invalid.glsl", Origin::Ghostty, [Fails; 4]),
    ("error_at_line_12.glsl", Origin::Corpus, [Fails; 4]),
];

/// Where `name` lives.
fn path(name: &str, origin: Origin) -> PathBuf {
    match origin {
        Origin::Corpus => corpus_path(name),
        Origin::Ghostty => ghostty_path(name),
    }
}

/// (column, caps) pairs of `api`'s context: its own caps, then the lower dialect forced.
fn columns(api: GlApi, caps: &GlCaps) -> [(usize, GlCaps); 2] {
    match api {
        GlApi::Gl33Core => [(0, caps.clone()), (1, at_version(caps, (3, 3)))],
        GlApi::Gles30 => [(2, caps.clone()), (3, at_version(caps, (3, 0)))],
    }
}

/// The dialect `select_dialect` must pick for `column`.
fn expected_dialect(column: usize, caps: &GlCaps) -> ShaderDialect {
    match column {
        0 => ShaderDialect::Glsl430Core,
        1 => ShaderDialect::Glsl330Core { pack420: true },
        2 => ShaderDialect::Essl31 {
            version: caps.version,
            implicit_conversions: true,
        },
        _ => ShaderDialect::Essl30,
    }
}

#[test]
fn every_corpus_file_builds_or_fails_as_expected() {
    let mut mismatches = Vec::new();
    for api in apis_under_test() {
        let h = EglHarness::new(api, Driver::Software).expect("surfaceless EGL context");
        for (column, caps) in columns(api, h.gl().caps()) {
            assert_eq!(
                select_dialect(caps.api, caps.version, &caps.shader_extensions),
                expected_dialect(column, &caps),
                "{}",
                COLUMNS[column]
            );
            let mut lib = ShaderLibrary::new(&caps);
            let chains: Vec<_> = TABLE
                .iter()
                .map(|(name, origin, _)| {
                    shaded::request_chain(&mut lib, h.gl(), &[load(&path(name, *origin))])
                })
                .collect();
            for ((name, _, expect), chain) in TABLE.iter().zip(chains) {
                let got = match settle(&mut lib, h.gl(), &chain) {
                    ChainStatus::Ready => Builds,
                    _ => Fails,
                };
                if got != expect[column] {
                    mismatches.push(format!(
                        "{name} under {}: expected {:?}, got {got:?}",
                        COLUMNS[column], expect[column]
                    ));
                }
            }
        }
    }
    assert!(mismatches.is_empty(), "{}", mismatches.join("\n"));
}

#[test]
fn a_line_12_error_maps_to_line_12_under_every_dialect() {
    let name = "error_at_line_12.glsl";
    for api in apis_under_test() {
        let h = EglHarness::new(api, Driver::Software).expect("surfaceless EGL context");
        for (column, caps) in columns(api, h.gl().caps()) {
            let mut lib = ShaderLibrary::new(&caps);
            let chain = shaded::request_chain(&mut lib, h.gl(), &[load(&corpus_path(name))]);
            let ChainStatus::Failed { file, log } = settle(&mut lib, h.gl(), &chain) else {
                panic!("{name} must fail under {}", COLUMNS[column]);
            };
            assert_eq!(file, 0);
            let mapped = map_info_log(&log.join("\n"), name);
            assert!(
                mapped
                    .iter()
                    .any(|l| l.starts_with("error_at_line_12.glsl:12:")),
                "{}: {mapped:?} from {log:?}",
                COLUMNS[column]
            );
        }
    }
}

#[test]
fn rejected_files_never_reach_the_compiler() {
    let read = |name: &str| std::fs::read(corpus_path(name)).expect("corpus file");
    assert!(matches!(
        validate(read("version_line.glsl")),
        Err(SourceError::VersionDirective { .. })
    ));
    assert!(matches!(
        validate(read("extension_line.glsl")),
        Err(SourceError::ExtensionDirective { .. })
    ));
    assert!(matches!(
        validate(read("reserved_ident.glsl")),
        Err(SourceError::Reserved { .. })
    ));
    assert!(matches!(
        validate(read("nul_byte.glsl")),
        Err(SourceError::Nul { .. })
    ));
}
