//! The shader library on a real context: caps, parallel and synchronous compiles, one counted
//! id per content, release, failures, context loss, the held-compiling seam, and the worker
//! thread (a loss or a release while it prepares a shader, the drop joining it).

#[path = "gl_runner/fixture.rs"]
mod fixture;
mod font_common;
mod golden_common;
#[path = "gl_runner/shaded.rs"]
mod shaded;

use std::time::{Duration, Instant};

use shaded::{corpus, inline, settle_shader, without_parallel, BROKEN, HALVES, PASSTHROUGH};
use tililix_render::gl::GlApi;
use tililix_render::shader::library::{
    FailureKind, ShaderFailure, ShaderLibrary, ShaderStatus, StackProgram,
};
use tililix_render::testing::{apis_under_test, Driver, EglHarness};

/// A surfaceless llvmpipe context speaking `api`.
fn harness(api: GlApi) -> EglHarness {
    EglHarness::new(api, Driver::Software).expect("surfaceless EGL context")
}

#[test]
fn llvmpipe_reports_the_shader_extensions_and_float_targets() {
    for api in apis_under_test() {
        let h = harness(api);
        let caps = h.gl().caps();
        let ext = caps.shader_extensions;
        assert!(ext.parallel_compile, "{api:?}: {ext:?}");
        assert!(caps.float_targets, "{api:?}");
        match api {
            GlApi::Gl33Core => assert!(ext.pack420 && !ext.implicit_conversions, "{ext:?}"),
            GlApi::Gles30 => assert!(ext.implicit_conversions && !ext.pack420, "{ext:?}"),
        }
    }
}

#[test]
fn a_parallel_compile_never_blocks_a_poll_and_reaches_ready() {
    for api in apis_under_test() {
        let h = harness(api);
        let mut lib = ShaderLibrary::new(h.gl().caps());
        let id = lib.request(h.gl(), &inline(PASSTHROUGH));
        assert_eq!(lib.status(id), ShaderStatus::Compiling, "{api:?}");
        assert!(lib.is_compiling(), "{api:?}");
        assert!(lib.program(id).is_none(), "{api:?}");
        let deadline = Instant::now() + Duration::from_secs(20);
        let mut reports = Vec::new();
        while lib.status(id) == ShaderStatus::Compiling {
            let started = Instant::now();
            reports.extend(lib.poll(h.gl()));
            assert!(
                started.elapsed() < Duration::from_millis(250),
                "{api:?}: a poll waited {:?}",
                started.elapsed()
            );
            assert!(Instant::now() < deadline, "{api:?}: never ready");
            std::thread::sleep(Duration::from_millis(2));
        }
        assert_eq!(reports, vec![(id, ShaderStatus::Ready)], "{api:?}");
        assert!(
            matches!(lib.program(id), Some(StackProgram::Ghostty(_))),
            "{api:?}"
        );
        assert!(!lib.is_compiling(), "{api:?}");
        h.gl().check_error().expect("warm-up left no GL error");
    }
}

#[test]
fn without_parallel_compile_the_request_links_at_once() {
    for api in apis_under_test() {
        let h = harness(api);
        let mut lib = ShaderLibrary::new(&without_parallel(h.gl().caps()));
        lib.refuse_worker();
        let a = lib.request(h.gl(), &inline(PASSTHROUGH));
        let b = lib.request(h.gl(), &inline(HALVES));
        assert_eq!(lib.status(a), ShaderStatus::Ready, "{api:?}");
        assert_eq!(lib.status(b), ShaderStatus::Ready, "{api:?}");
        assert_eq!(lib.live_programs(), 2, "{api:?}");
        assert_eq!(
            lib.poll(h.gl()),
            vec![(a, ShaderStatus::Ready), (b, ShaderStatus::Ready)],
            "{api:?}"
        );
        assert!(lib.poll(h.gl()).is_empty(), "{api:?}: reported once");
    }
}

#[test]
fn the_same_source_is_one_counted_shader_and_ids_are_never_reused() {
    for api in apis_under_test() {
        let h = harness(api);
        let mut lib = ShaderLibrary::new(h.gl().caps());
        let a = lib.request(h.gl(), &inline(PASSTHROUGH));
        let b = lib.request(h.gl(), &inline(PASSTHROUGH));
        assert_eq!(a, b, "{api:?}");
        let other = lib.request(h.gl(), &inline(HALVES));
        assert_ne!(other, a, "{api:?}: another content");
        assert_eq!(settle_shader(&mut lib, h.gl(), a), ShaderStatus::Ready);
        lib.release(h.gl(), a);
        assert_eq!(
            lib.status(a),
            ShaderStatus::Ready,
            "{api:?}: one reference left"
        );
        lib.release(h.gl(), b);
        assert!(
            matches!(lib.status(a), ShaderStatus::Failed(ShaderFailure { log, .. })
                if log == ["unknown shader"]),
            "{api:?}: gone after its last release"
        );
        assert_eq!(lib.live_programs(), 1, "{api:?}: the other shader stays");
        let again = lib.request(h.gl(), &inline(PASSTHROUGH));
        assert!(again != a && again != other, "{api:?}: a fresh id");
        lib.release(h.gl(), again);
        lib.release(h.gl(), other);
        assert_eq!(lib.live_programs(), 0, "{api:?}");
        h.gl().check_error().expect("no GL error");
    }
}

#[test]
fn a_broken_shader_fails_with_the_driver_log() {
    for api in apis_under_test() {
        let h = harness(api);
        let mut lib = ShaderLibrary::new(h.gl().caps());
        let id = lib.request(h.gl(), &inline(BROKEN));
        match settle_shader(&mut lib, h.gl(), id) {
            ShaderStatus::Failed(ShaderFailure {
                kind: FailureKind::Compile,
                log,
            }) => assert!(
                log.iter().any(|l| l.contains("undeclared_name")),
                "{api:?}: {log:?}"
            ),
            other => panic!("{api:?}: {other:?}"),
        }
        assert!(lib.worker_running(), "{api:?}: it failed on the worker");
        assert!(lib.program(id).is_none());
        assert_eq!(
            lib.live_programs(),
            0,
            "{api:?}: a failed program holds nothing"
        );
        h.gl().check_error().expect("no GL error");
    }
}

#[test]
fn a_failed_shader_compiles_again_on_the_next_request() {
    for api in apis_under_test() {
        let h = harness(api);
        let mut lib = ShaderLibrary::new(h.gl().caps());
        let first = lib.request(h.gl(), &inline(BROKEN));
        assert!(matches!(
            settle_shader(&mut lib, h.gl(), first),
            ShaderStatus::Failed(_)
        ));
        let again = lib.request(h.gl(), &inline(BROKEN));
        assert_eq!(again, first, "{api:?}: one id per content");
        assert_eq!(lib.status(again), ShaderStatus::Compiling, "{api:?}");
        assert_eq!(lib.live_programs(), 1, "{api:?}: compiling again");
        assert!(matches!(
            settle_shader(&mut lib, h.gl(), again),
            ShaderStatus::Failed(ShaderFailure {
                kind: FailureKind::Compile,
                ..
            })
        ));
        lib.release(h.gl(), first);
        lib.release(h.gl(), again);
        assert_eq!(lib.live_programs(), 0, "{api:?}");
        h.gl().check_error().expect("no GL error");
    }
}

#[test]
fn after_a_context_loss_the_next_poll_recompiles() {
    for api in apis_under_test() {
        let h = harness(api);
        let mut lib = ShaderLibrary::new(h.gl().caps());
        let id = lib.request(h.gl(), &inline(HALVES));
        assert_eq!(settle_shader(&mut lib, h.gl(), id), ShaderStatus::Ready);
        lib.context_lost();
        assert_eq!(lib.status(id), ShaderStatus::Compiling, "{api:?}");
        assert!(lib.program(id).is_none(), "{api:?}");
        assert!(lib.is_compiling(), "{api:?}: the caller keeps polling");
        assert_eq!(lib.live_programs(), 0, "{api:?}: handles forgotten");
        assert_eq!(
            settle_shader(&mut lib, h.gl(), id),
            ShaderStatus::Ready,
            "{api:?}"
        );
        assert!(lib.program(id).is_some());
    }
}

#[test]
fn a_held_shader_reports_compiling_until_released() {
    for api in apis_under_test() {
        let h = harness(api);
        let mut lib = ShaderLibrary::new(&without_parallel(h.gl().caps()));
        let id = lib.request(h.gl(), &inline(HALVES));
        lib.hold_compiling(id, true);
        for _ in 0..3 {
            assert!(lib.poll(h.gl()).is_empty(), "{api:?}");
        }
        assert_eq!(lib.status(id), ShaderStatus::Compiling);
        assert!(lib.program(id).is_none());
        assert!(lib.is_compiling());
        lib.hold_compiling(id, false);
        assert_eq!(
            settle_shader(&mut lib, h.gl(), id),
            ShaderStatus::Ready,
            "{api:?}"
        );
        assert!(!lib.is_compiling());
    }
}

#[test]
fn a_shader_requested_while_the_context_is_lost_compiles_and_releases() {
    for api in apis_under_test() {
        let h = harness(api);
        let mut lib = ShaderLibrary::new(h.gl().caps());
        let old = lib.request(h.gl(), &inline(HALVES));
        assert_eq!(settle_shader(&mut lib, h.gl(), old), ShaderStatus::Ready);
        lib.context_lost();
        let new = lib.request(h.gl(), &inline(PASSTHROUGH));
        assert_eq!(lib.status(new), ShaderStatus::Compiling, "{api:?}");
        assert_eq!(
            settle_shader(&mut lib, h.gl(), new),
            ShaderStatus::Ready,
            "{api:?}"
        );
        assert_eq!(
            settle_shader(&mut lib, h.gl(), old),
            ShaderStatus::Ready,
            "{api:?}"
        );
        lib.release(h.gl(), new);
        lib.release(h.gl(), old);
        assert_eq!(lib.live_programs(), 0, "{api:?}: every reference released");
        h.gl().check_error().expect("no GL error");
    }
}

#[test]
fn a_context_loss_while_a_job_runs_installs_nothing_from_before_it() {
    for api in apis_under_test() {
        let h = harness(api);
        let mut lib = ShaderLibrary::new(h.gl().caps());
        let id = lib.request(h.gl(), &corpus("image_probe.glsl"));
        assert!(lib.worker_running(), "{api:?}");
        lib.context_lost();
        assert!(
            !lib.worker_running(),
            "{api:?}: the worker and its channels are dropped"
        );
        assert_eq!((lib.live_programs(), lib.live_images()), (0, 0), "{api:?}");
        assert_eq!(
            settle_shader(&mut lib, h.gl(), id),
            ShaderStatus::Ready,
            "{api:?}"
        );
        assert!(lib.worker_running(), "{api:?}: a new worker prepared it");
        assert_eq!((lib.live_programs(), lib.live_images()), (1, 1), "{api:?}");
        lib.release(h.gl(), id);
    }
}

#[test]
fn a_release_while_a_job_runs_deletes_its_late_result() {
    for api in apis_under_test() {
        let h = harness(api);
        let mut lib = ShaderLibrary::new(h.gl().caps());
        let warm = lib.request(h.gl(), &inline(HALVES));
        assert_eq!(
            settle_shader(&mut lib, h.gl(), warm),
            ShaderStatus::Ready,
            "{api:?}"
        );
        let before = h.live_names();
        let id = lib.request(h.gl(), &corpus("image_probe.glsl"));
        let deadline = Instant::now() + Duration::from_secs(30);
        // Its first object exists, so the worker started the job: it can no longer skip it.
        while h.live_names() == before {
            assert!(
                Instant::now() < deadline,
                "{api:?}: the worker made nothing"
            );
            std::thread::sleep(Duration::from_millis(1));
        }
        lib.release(h.gl(), id);
        assert!(lib.is_compiling(), "{api:?}: its late result is awaited");
        while lib.is_compiling() {
            assert!(
                Instant::now() < deadline,
                "{api:?}: the late result never came"
            );
            lib.poll(h.gl());
            std::thread::sleep(Duration::from_millis(2));
        }
        assert_eq!(
            h.live_names(),
            before,
            "{api:?}: its programs and image are deleted"
        );
        assert_eq!((lib.live_programs(), lib.live_images()), (1, 0), "{api:?}");
        lib.release(h.gl(), warm);
    }
}

#[test]
fn dropping_the_library_joins_every_worker_it_started() {
    for api in apis_under_test() {
        let h = harness(api);
        let mut lib = ShaderLibrary::new(h.gl().caps());
        lib.request(h.gl(), &corpus("image_probe.glsl"));
        let retired = lib.worker_probe().expect("a worker");
        lib.context_lost();
        lib.poll(h.gl());
        let current = lib
            .worker_probe()
            .expect("a new worker restarted the shader");
        drop(lib);
        assert_eq!(
            (retired.strong_count(), current.strong_count()),
            (0, 0),
            "{api:?}: both threads ended before the drop returned"
        );
    }
}
