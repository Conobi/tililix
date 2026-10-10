//! The shader library on a real context: caps, parallel and synchronous compiles, sharing,
//! release, failures, context loss and the held-compiling seam.

use tililix_render::gl::GlApi;
use tililix_render::testing::{apis_under_test, Driver, EglHarness};

#[test]
fn llvmpipe_reports_the_shader_extensions() {
    for api in apis_under_test() {
        let h = EglHarness::new(api, Driver::Software).expect("surfaceless EGL context");
        let ext = h.gl().caps().shader_extensions;
        assert!(ext.parallel_compile, "{api:?}: {ext:?}");
        match api {
            GlApi::Gl33Core => assert!(ext.pack420 && !ext.implicit_conversions, "{ext:?}"),
            GlApi::Gles30 => assert!(ext.implicit_conversions && !ext.pack420, "{ext:?}"),
        }
    }
}
