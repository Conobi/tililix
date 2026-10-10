//! The shader library on a real context: caps, parallel and synchronous compiles, sharing,
//! release, failures, context loss and the held-compiling seam.

#[path = "gl_runner/fixture.rs"]
mod fixture;
mod font_common;
mod golden_common;
#[path = "gl_runner/shaded.rs"]
mod shaded;

use std::time::{Duration, Instant};

use shaded::{inline, settle, without_parallel, BROKEN, HALVES, PASSTHROUGH};
use tililix_render::gl::GlApi;
use tililix_render::shader::library::{ChainStatus, ShaderLibrary};
use tililix_render::testing::{apis_under_test, Driver, EglHarness};

/// A surfaceless llvmpipe context speaking `api`.
fn harness(api: GlApi) -> EglHarness {
    EglHarness::new(api, Driver::Software).expect("surfaceless EGL context")
}

#[test]
fn llvmpipe_reports_the_shader_extensions() {
    for api in apis_under_test() {
        let h = harness(api);
        let ext = h.gl().caps().shader_extensions;
        assert!(ext.parallel_compile, "{api:?}: {ext:?}");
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
        let chain = lib.request_chain(h.gl(), &[inline(PASSTHROUGH)]);
        assert_eq!(lib.status(chain), ChainStatus::Compiling, "{api:?}");
        assert!(lib.is_compiling(), "{api:?}");
        assert!(lib.programs(chain).is_none(), "{api:?}");
        let deadline = Instant::now() + Duration::from_secs(20);
        let mut reports = Vec::new();
        while lib.status(chain) == ChainStatus::Compiling {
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
        assert_eq!(reports, vec![(chain, ChainStatus::Ready)], "{api:?}");
        assert_eq!(lib.programs(chain).map(<[_]>::len), Some(1), "{api:?}");
        assert!(!lib.is_compiling(), "{api:?}");
        h.gl().check_error().expect("warm-up left no GL error");
    }
}

#[test]
fn without_parallel_compile_the_request_links_at_once() {
    for api in apis_under_test() {
        let h = harness(api);
        let mut lib = ShaderLibrary::new(&without_parallel(h.gl().caps()));
        let chain = lib.request_chain(h.gl(), &[inline(PASSTHROUGH), inline(HALVES)]);
        assert_eq!(lib.status(chain), ChainStatus::Ready, "{api:?}");
        assert_eq!(lib.programs(chain).map(<[_]>::len), Some(2), "{api:?}");
        assert_eq!(
            lib.poll(h.gl()),
            vec![(chain, ChainStatus::Ready)],
            "{api:?}"
        );
        assert!(lib.poll(h.gl()).is_empty(), "{api:?}: reported once");
    }
}

#[test]
fn the_same_source_list_is_one_counted_chain() {
    for api in apis_under_test() {
        let h = harness(api);
        let mut lib = ShaderLibrary::new(h.gl().caps());
        let a = lib.request_chain(h.gl(), &[inline(PASSTHROUGH)]);
        let b = lib.request_chain(h.gl(), &[inline(PASSTHROUGH)]);
        assert_eq!(a, b, "{api:?}");
        assert_eq!(settle(&mut lib, h.gl(), a), ChainStatus::Ready);
        lib.release_chain(h.gl(), a);
        assert_eq!(
            lib.status(a),
            ChainStatus::Ready,
            "{api:?}: one reference left"
        );
        lib.release_chain(h.gl(), b);
        assert!(
            matches!(lib.status(a), ChainStatus::Failed { file: 0, .. }),
            "{api:?}: unknown after the last release"
        );
        assert_eq!(lib.live_programs(), 0, "{api:?}");
        h.gl().check_error().expect("no GL error");
    }
}

#[test]
fn chains_share_programs_by_content() {
    for api in apis_under_test() {
        let h = harness(api);
        let mut lib = ShaderLibrary::new(h.gl().caps());
        let both = lib.request_chain(h.gl(), &[inline(PASSTHROUGH), inline(HALVES)]);
        let one = lib.request_chain(h.gl(), &[inline(HALVES)]);
        assert_ne!(both, one);
        assert_eq!(settle(&mut lib, h.gl(), both), ChainStatus::Ready);
        assert_eq!(settle(&mut lib, h.gl(), one), ChainStatus::Ready);
        let shared = lib.programs(one).expect("ready")[0];
        assert_eq!(lib.programs(both).expect("ready")[1], shared, "{api:?}");
        assert_eq!(lib.live_programs(), 2, "{api:?}");
        lib.release_chain(h.gl(), both);
        assert_eq!(lib.live_programs(), 1, "{api:?}: the shared program stays");
        assert_eq!(lib.programs(one).expect("still ready")[0], shared);
        lib.release_chain(h.gl(), one);
        assert_eq!(lib.live_programs(), 0, "{api:?}");
    }
}

#[test]
fn a_failing_file_fails_the_whole_chain_and_is_named() {
    for api in apis_under_test() {
        let h = harness(api);
        let mut lib = ShaderLibrary::new(h.gl().caps());
        let chain = lib.request_chain(h.gl(), &[inline(PASSTHROUGH), inline(BROKEN)]);
        match settle(&mut lib, h.gl(), chain) {
            ChainStatus::Failed { file, log } => {
                assert_eq!(file, 1, "{api:?}");
                assert!(
                    log.iter().any(|l| l.contains("undeclared_name")),
                    "{api:?}: {log:?}"
                );
            }
            other => panic!("{api:?}: {other:?}"),
        }
        assert!(lib.programs(chain).is_none());
        assert!(
            !lib.composite_failed(chain),
            "{api:?}: its own pass failed, not the composite"
        );
        h.gl().check_error().expect("no GL error");
    }
}

#[test]
fn chains_of_no_file_or_more_than_16_fail_without_compiling() {
    let h = harness(GlApi::Gles30);
    let mut lib = ShaderLibrary::new(h.gl().caps());
    let empty = lib.request_chain(h.gl(), &[]);
    let long = lib.request_chain(h.gl(), &vec![inline(PASSTHROUGH); 17]);
    for chain in [empty, long] {
        assert!(matches!(
            lib.status(chain),
            ChainStatus::Failed { file: 0, .. }
        ));
    }
    assert_eq!(lib.live_programs(), 0);
}

#[test]
fn after_a_context_loss_the_next_poll_recompiles() {
    for api in apis_under_test() {
        let h = harness(api);
        let mut lib = ShaderLibrary::new(h.gl().caps());
        let chain = lib.request_chain(h.gl(), &[inline(HALVES)]);
        assert_eq!(settle(&mut lib, h.gl(), chain), ChainStatus::Ready);
        lib.context_lost();
        assert_eq!(lib.status(chain), ChainStatus::Compiling, "{api:?}");
        assert!(lib.programs(chain).is_none(), "{api:?}");
        assert!(lib.is_compiling(), "{api:?}: the caller keeps polling");
        assert_eq!(lib.live_programs(), 0, "{api:?}: handles forgotten");
        assert_eq!(
            settle(&mut lib, h.gl(), chain),
            ChainStatus::Ready,
            "{api:?}"
        );
        assert!(lib.programs(chain).is_some());
    }
}

#[test]
fn a_held_chain_reports_compiling_until_released() {
    for api in apis_under_test() {
        let h = harness(api);
        let mut lib = ShaderLibrary::new(&without_parallel(h.gl().caps()));
        let chain = lib.request_chain(h.gl(), &[inline(HALVES)]);
        lib.hold_compiling(chain, true);
        for _ in 0..3 {
            assert!(lib.poll(h.gl()).is_empty(), "{api:?}");
        }
        assert_eq!(lib.status(chain), ChainStatus::Compiling);
        assert!(lib.programs(chain).is_none());
        assert!(lib.is_compiling());
        lib.hold_compiling(chain, false);
        assert_eq!(
            lib.poll(h.gl()),
            vec![(chain, ChainStatus::Ready)],
            "{api:?}"
        );
        assert!(!lib.is_compiling());
    }
}

#[test]
fn a_chain_requested_while_the_context_is_lost_compiles_and_releases() {
    for api in apis_under_test() {
        let h = harness(api);
        let mut lib = ShaderLibrary::new(h.gl().caps());
        let old = lib.request_chain(h.gl(), &[inline(HALVES)]);
        assert_eq!(settle(&mut lib, h.gl(), old), ChainStatus::Ready);
        lib.context_lost();
        let new = lib.request_chain(h.gl(), &[inline(PASSTHROUGH)]);
        assert_eq!(lib.status(new), ChainStatus::Compiling, "{api:?}");
        assert_eq!(settle(&mut lib, h.gl(), new), ChainStatus::Ready, "{api:?}");
        assert_eq!(settle(&mut lib, h.gl(), old), ChainStatus::Ready, "{api:?}");
        lib.release_chain(h.gl(), new);
        lib.release_chain(h.gl(), old);
        assert_eq!(lib.live_programs(), 0, "{api:?}: every reference released");
        h.gl().check_error().expect("no GL error");
    }
}

/// A failed chain is never handed out again: a request for the same sources while the old
/// one is still held gets a new chain whose failed programs compile again (a reload retries),
/// and the old holder keeps its own id until it lets go.
#[test]
fn a_failed_chain_is_compiled_again_by_the_next_request() {
    for api in apis_under_test() {
        let h = harness(api);
        let mut lib = ShaderLibrary::new(h.gl().caps());
        let first = lib.request_chain(h.gl(), &[inline(BROKEN)]);
        assert!(matches!(
            settle(&mut lib, h.gl(), first),
            ChainStatus::Failed { .. }
        ));
        let again = lib.request_chain(h.gl(), &[inline(BROKEN)]);
        assert_ne!(again, first, "{api:?}: a failed chain is not reused");
        assert_eq!(lib.status(again), ChainStatus::Compiling, "{api:?}");
        assert_eq!(
            lib.live_programs(),
            1,
            "{api:?}: the failed program compiles again"
        );
        assert!(matches!(
            settle(&mut lib, h.gl(), again),
            ChainStatus::Failed { file: 0, .. }
        ));

        // The new chain stays the one handed out for these sources after the old holder
        // lets go (held, so it is not failed and may be shared).
        lib.hold_compiling(again, true);
        lib.release_chain(h.gl(), first);
        let shared = lib.request_chain(h.gl(), &[inline(BROKEN)]);
        assert_eq!(
            shared, again,
            "{api:?}: the old release kept the new mapping"
        );
        lib.release_chain(h.gl(), shared);
        lib.release_chain(h.gl(), again);
        assert!(
            matches!(lib.status(again), ChainStatus::Failed { log, .. }
                if log == ["unknown shader chain"]),
            "{api:?}: gone after its last release"
        );
        assert_eq!(lib.live_programs(), 0, "{api:?}");
        h.gl().check_error().expect("no GL error");
    }
}
