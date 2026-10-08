//! GL loader: symbol and version gate, capabilities, programs and shader prefixes, under GLES 3.0
//! and GL 3.3 core on llvmpipe (surfaceless EGL).

use std::ffi::c_void;

use tililix_render::gl::ResetStatus;
use tililix_render::gl::{shader_prefix, Gl, GlApi};
use tililix_render::testing::{apis_under_test, Driver, EglHarness};
use tililix_render::types::GlError;

/// Stands in for every entry point the version gate must refuse before any call.
extern "C" fn never_called() {}

/// `glGetString` of a GLES 2.0 driver.
extern "C" fn get_string_es20(_name: u32) -> *const u8 {
    c"OpenGL ES 2.0 Fake".as_ptr().cast::<u8>()
}

/// `glGetString` of a desktop GL 3.2 driver.
extern "C" fn get_string_gl32(_name: u32) -> *const u8 {
    c"3.2 (Core Profile) Fake".as_ptr().cast::<u8>()
}

/// `glGetString` of a GLES 3.2 driver: the wrong API for `Gl33Core`.
extern "C" fn get_string_es32(_name: u32) -> *const u8 {
    c"OpenGL ES 3.2 Fake".as_ptr().cast::<u8>()
}

/// A lookup resolving every name, with `glGetString` answered by `get_string`.
fn fake_lookup(get_string: extern "C" fn(u32) -> *const u8) -> impl FnMut(&str) -> *const c_void {
    move |name: &str| {
        if name == "glGetString" {
            get_string as *const c_void
        } else {
            never_called as *const c_void
        }
    }
}

#[test]
fn a_lookup_that_finds_nothing_is_missing_symbol() {
    for api in [GlApi::Gles30, GlApi::Gl33Core] {
        let Err(err) = Gl::load_with(api, &mut |_: &str| -> *const c_void { std::ptr::null() })
        else {
            panic!("{api:?}: loading with no symbols must fail");
        };
        assert!(matches!(err, GlError::MissingSymbol(_)), "{api:?}: {err:?}");
    }
}

#[test]
fn the_first_missing_symbol_is_named() {
    let mut lookup = |name: &str| -> *const c_void {
        if name == "glFenceSync" {
            std::ptr::null()
        } else {
            never_called as *const c_void
        }
    };
    let Err(err) = Gl::load_with(GlApi::Gles30, &mut lookup) else {
        panic!("loading without glFenceSync must fail");
    };
    assert!(
        matches!(&err, GlError::MissingSymbol(name) if name == "glFenceSync"),
        "{err:?}"
    );
}

#[test]
fn old_or_wrong_api_versions_are_refused_before_any_other_call() {
    let cases: [(GlApi, extern "C" fn(u32) -> *const u8, &str); 3] = [
        (GlApi::Gles30, get_string_es20, "OpenGL ES 2.0"),
        (GlApi::Gl33Core, get_string_gl32, "3.2 (Core Profile)"),
        (GlApi::Gl33Core, get_string_es32, "OpenGL ES 3.2"),
    ];
    for (api, get_string, shown) in cases {
        let Err(err) = Gl::load_with(api, &mut fake_lookup(get_string)) else {
            panic!("{api:?} must refuse {shown}");
        };
        match err {
            GlError::Version { found } => assert!(found.contains(shown), "{api:?}: {found}"),
            other => panic!("{api:?}: {other:?}"),
        }
    }
}

#[test]
fn shader_prefix_names_the_dialect() {
    assert_eq!(shader_prefix(GlApi::Gl33Core), "#version 330 core\n");
    let es = shader_prefix(GlApi::Gles30);
    assert!(es.starts_with("#version 300 es\n"), "{es}");
    assert!(es.contains("precision highp float;"), "{es}");
    assert!(es.contains("precision highp int;"), "{es}");
}

#[test]
fn loads_on_both_apis_with_caps() {
    for api in apis_under_test() {
        let h = EglHarness::new(api, Driver::Software).expect("surfaceless EGL context");
        let caps = h.gl().caps();
        assert_eq!(caps.api, api);
        let minimum = match api {
            GlApi::Gl33Core => (3, 3),
            GlApi::Gles30 => (3, 0),
        };
        assert!(caps.version >= minimum, "{api:?}: {:?}", caps.version);
        assert!(
            caps.max_texture_size >= 2048,
            "{api:?}: {}",
            caps.max_texture_size
        );
        assert!(
            caps.renderer.contains("llvmpipe"),
            "{api:?}: {}",
            caps.renderer
        );
        assert!(caps.is_software(), "{api:?}");
        assert_eq!(h.gl().reset_status(), ResetStatus::Ok, "{api:?}");
        h.gl().check_error().expect("no GL error after load");
    }
}

#[test]
fn the_first_harness_fixes_the_driver() {
    let _software = EglHarness::new(GlApi::Gles30, Driver::Software).expect("software harness");
    let Err(err) = EglHarness::new(GlApi::Gles30, Driver::Default) else {
        panic!("a second driver in one process must be refused");
    };
    assert!(err.to_string().contains("Software"), "{err}");
}

/// Prints the render node's driver; the first harness of a process fixes the driver, so run
/// it alone: `--ignored default_driver`.
#[test]
#[ignore = "needs its own process: run with --ignored default_driver"]
fn default_driver_reports_its_renderer() {
    for api in apis_under_test() {
        let h = EglHarness::new(api, Driver::Default).expect("render-node EGL context");
        let caps = h.gl().caps();
        println!(
            "{api:?}: {} / {} {:?}, software: {}, timer query: {}",
            caps.vendor,
            caps.renderer,
            caps.version,
            caps.is_software(),
            caps.timer_query
        );
    }
}

#[test]
fn every_program_links_on_both_apis() {
    for api in apis_under_test() {
        let h = EglHarness::new(api, Driver::Software).expect("Gl::load builds every program");
        h.gl().check_error().expect("no GL error after linking");
    }
}
