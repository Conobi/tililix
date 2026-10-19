//! libcanberra, opened at run time with `libloading`. Every `unsafe` of
//! tililix-gtk lives here, each call wrapped in a safe function; the crate
//! root denies `unsafe_code` everywhere else. libghostty-vt is reached only
//! through tililix-vt's safe API.
//!
//! libcanberra is optional: a missing library or symbol is an `Err`, never a
//! crash. Its API is thread-safe, but a [`Context`] is `!Send`, so it stays
//! on the thread that made it (the event-sound worker). Finish callbacks are
//! never registered, so libcanberra never calls back into Rust.

use std::ffi::{c_char, c_int, c_void, CStr, CString};
use std::ptr::NonNull;
use std::rc::Rc;

use libloading::Library;

/// The soname libcanberra 0.x installs.
pub(crate) const CANBERRA_SONAME: &str = "libcanberra.so.0";
/// `CA_ERROR_INVALID`: a bad argument (here, a string with a NUL byte).
pub(crate) const CA_ERROR_INVALID: c_int = -2;
/// `CA_ERROR_NODRIVER`: the requested driver is not installed.
#[cfg(test)]
pub(crate) const CA_ERROR_NODRIVER: c_int = -5;

/// Opaque `ca_context`.
#[repr(C)]
struct CaContext {
    _private: [u8; 0],
}

/// Opaque `ca_proplist`.
#[repr(C)]
struct CaProplist {
    _private: [u8; 0],
}

type ContextCreate = unsafe extern "C" fn(*mut *mut CaContext) -> c_int;
type ContextFn = unsafe extern "C" fn(*mut CaContext) -> c_int;
type ContextSetDriver = unsafe extern "C" fn(*mut CaContext, *const c_char) -> c_int;
type ContextChangeProps = unsafe extern "C" fn(*mut CaContext, *mut CaProplist) -> c_int;
type FinishCallback = Option<unsafe extern "C" fn(*mut CaContext, u32, c_int, *mut c_void)>;
type ContextPlayFull = unsafe extern "C" fn(
    *mut CaContext,
    u32,
    *mut CaProplist,
    FinishCallback,
    *mut c_void,
) -> c_int;
type ContextCancel = unsafe extern "C" fn(*mut CaContext, u32) -> c_int;
type ProplistCreate = unsafe extern "C" fn(*mut *mut CaProplist) -> c_int;
type ProplistDestroy = unsafe extern "C" fn(*mut CaProplist) -> c_int;
type ProplistSets = unsafe extern "C" fn(*mut CaProplist, *const c_char, *const c_char) -> c_int;
type Strerror = unsafe extern "C" fn(c_int) -> *const c_char;

/// libcanberra's entry points, resolved once. Valid while the `Library`
/// beside them in [`Canberra`] is loaded.
struct Fns {
    context_create: ContextCreate,
    context_destroy: ContextFn,
    context_set_driver: ContextSetDriver,
    context_open: ContextFn,
    context_change_props_full: ContextChangeProps,
    context_play_full: ContextPlayFull,
    context_cancel: ContextCancel,
    proplist_create: ProplistCreate,
    proplist_destroy: ProplistDestroy,
    proplist_sets: ProplistSets,
    strerror: Strerror,
}

/// A loaded libcanberra. Shared by the contexts made from it (`Rc`), so it
/// is unloaded only after the last one is destroyed.
pub(crate) struct Canberra {
    fns: Fns,
    _lib: Library,
}

/// Why libcanberra could not be loaded.
#[derive(Debug, thiserror::Error)]
pub(crate) enum LoadError {
    #[error("cannot load {soname}: {source}")]
    Library {
        soname: String,
        #[source]
        source: libloading::Error,
    },
    #[error("{soname} has no {symbol}")]
    Symbol {
        soname: String,
        symbol: &'static str,
    },
}

/// A failed libcanberra call: its error code and `ca_strerror` text.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{message} ({code})")]
pub(crate) struct CaError {
    pub code: c_int,
    pub message: String,
}

/// Copies the function pointer `name` out of `lib`.
///
/// # Safety
/// `T` must be the exact C prototype of `name`.
unsafe fn symbol<T: Copy>(lib: &Library, soname: &str, name: &'static str) -> Result<T, LoadError> {
    // SAFETY: the caller guarantees `T` matches the symbol's prototype.
    unsafe { lib.get::<T>(name.as_bytes()) }
        .map(|found| *found)
        .map_err(|_| LoadError::Symbol {
            soname: soname.to_owned(),
            symbol: name,
        })
}

impl Canberra {
    /// Loads `soname` (normally [`CANBERRA_SONAME`]) and resolves the calls used here.
    pub(crate) fn load(soname: &str) -> Result<Rc<Self>, LoadError> {
        // SAFETY: loading runs libcanberra's initialisers, which only set up
        // its own state.
        let lib = unsafe { Library::new(soname) }.map_err(|source| LoadError::Library {
            soname: soname.to_owned(),
            source,
        })?;
        // SAFETY: each type is the prototype from <canberra.h> 0.30.
        let fns = unsafe {
            Fns {
                context_create: symbol(&lib, soname, "ca_context_create")?,
                context_destroy: symbol(&lib, soname, "ca_context_destroy")?,
                context_set_driver: symbol(&lib, soname, "ca_context_set_driver")?,
                context_open: symbol(&lib, soname, "ca_context_open")?,
                context_change_props_full: symbol(&lib, soname, "ca_context_change_props_full")?,
                context_play_full: symbol(&lib, soname, "ca_context_play_full")?,
                context_cancel: symbol(&lib, soname, "ca_context_cancel")?,
                proplist_create: symbol(&lib, soname, "ca_proplist_create")?,
                proplist_destroy: symbol(&lib, soname, "ca_proplist_destroy")?,
                proplist_sets: symbol(&lib, soname, "ca_proplist_sets")?,
                strerror: symbol(&lib, soname, "ca_strerror")?,
            }
        };
        Ok(Rc::new(Self { fns, _lib: lib }))
    }

    /// `Ok` for `CA_SUCCESS`, else the code with its text.
    fn check(&self, code: c_int) -> Result<(), CaError> {
        if code == 0 {
            return Ok(());
        }
        // SAFETY: `ca_strerror` returns a static string, or NULL for an
        // unknown code.
        let text = unsafe { (self.fns.strerror)(code) };
        let message = if text.is_null() {
            "unknown error".to_owned()
        } else {
            // SAFETY: non-NULL, NUL-terminated and static (see above).
            unsafe { CStr::from_ptr(text) }
                .to_string_lossy()
                .into_owned()
        };
        Err(CaError { code, message })
    }
}

/// `value` as a C string; a NUL byte inside is `CA_ERROR_INVALID`.
fn c_string(value: &str) -> Result<CString, CaError> {
    CString::new(value).map_err(|_| CaError {
        code: CA_ERROR_INVALID,
        message: "a property contains a NUL byte".to_owned(),
    })
}

/// A `ca_proplist`, destroyed on drop. libcanberra copies what it needs.
struct Proplist<'a> {
    lib: &'a Canberra,
    raw: NonNull<CaProplist>,
}

impl<'a> Proplist<'a> {
    fn new(lib: &'a Canberra, props: &[(&str, &str)]) -> Result<Self, CaError> {
        let mut raw = std::ptr::null_mut();
        // SAFETY: `raw` is a valid out-pointer.
        lib.check(unsafe { (lib.fns.proplist_create)(&mut raw) })?;
        let raw = NonNull::new(raw).ok_or_else(|| CaError {
            code: CA_ERROR_INVALID,
            message: "ca_proplist_create returned NULL".to_owned(),
        })?;
        let list = Self { lib, raw };
        for (key, value) in props {
            let (key, value) = (c_string(key)?, c_string(value)?);
            // SAFETY: `list.raw` is live; both strings are NUL-terminated
            // and outlive the call, which copies them.
            lib.check(unsafe {
                (lib.fns.proplist_sets)(list.raw.as_ptr(), key.as_ptr(), value.as_ptr())
            })?;
        }
        Ok(list)
    }
}

impl Drop for Proplist<'_> {
    fn drop(&mut self) {
        // SAFETY: `raw` came from `ca_proplist_create` and is destroyed once.
        unsafe { (self.lib.fns.proplist_destroy)(self.raw.as_ptr()) };
    }
}

/// An open `ca_context` on one named driver, destroyed on drop.
pub(crate) struct Context {
    lib: Rc<Canberra>,
    raw: NonNull<CaContext>,
}

impl Context {
    /// A context on exactly `driver`, with `props` set, opened. A driver is
    /// always named: with none, libcanberra would try every installed
    /// backend, the gstreamer one included.
    pub(crate) fn open(
        lib: &Rc<Canberra>,
        driver: &str,
        props: &[(&str, &str)],
    ) -> Result<Self, CaError> {
        let mut raw = std::ptr::null_mut();
        // SAFETY: `raw` is a valid out-pointer.
        lib.check(unsafe { (lib.fns.context_create)(&mut raw) })?;
        let raw = NonNull::new(raw).ok_or_else(|| CaError {
            code: CA_ERROR_INVALID,
            message: "ca_context_create returned NULL".to_owned(),
        })?;
        // From here on, drop destroys the context on every error path.
        let context = Self {
            lib: Rc::clone(lib),
            raw,
        };
        let driver = c_string(driver)?;
        // SAFETY: live context, NUL-terminated name (copied by libcanberra).
        lib.check(unsafe { (lib.fns.context_set_driver)(raw.as_ptr(), driver.as_ptr()) })?;
        context.change_props(props)?;
        // SAFETY: live context.
        lib.check(unsafe { (lib.fns.context_open)(raw.as_ptr()) })?;
        Ok(context)
    }

    /// Sets or replaces context-wide properties (the sound theme, for one).
    pub(crate) fn change_props(&self, props: &[(&str, &str)]) -> Result<(), CaError> {
        let list = Proplist::new(&self.lib, props)?;
        // SAFETY: live context and proplist; libcanberra copies the list.
        self.lib.check(unsafe {
            (self.lib.fns.context_change_props_full)(self.raw.as_ptr(), list.raw.as_ptr())
        })
    }

    /// Starts a sound under playback `id`, with no finish callback.
    pub(crate) fn play(&self, id: u32, props: &[(&str, &str)]) -> Result<(), CaError> {
        let list = Proplist::new(&self.lib, props)?;
        // SAFETY: live context and proplist; no callback, so no user data.
        self.lib.check(unsafe {
            (self.lib.fns.context_play_full)(
                self.raw.as_ptr(),
                id,
                list.raw.as_ptr(),
                None,
                std::ptr::null_mut(),
            )
        })
    }

    /// Stops every sound started under `id`.
    pub(crate) fn cancel(&self, id: u32) -> Result<(), CaError> {
        // SAFETY: live context.
        self.lib
            .check(unsafe { (self.lib.fns.context_cancel)(self.raw.as_ptr(), id) })
    }
}

impl Drop for Context {
    fn drop(&mut self) {
        // SAFETY: `raw` came from `ca_context_create` and is destroyed once.
        unsafe { (self.lib.fns.context_destroy)(self.raw.as_ptr()) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// libcanberra, or `None` (said on stderr) where it is not installed.
    fn installed() -> Option<Rc<Canberra>> {
        match Canberra::load(CANBERRA_SONAME) {
            Ok(lib) => Some(lib),
            Err(e) => {
                eprintln!("skipped: {e}");
                None
            }
        }
    }

    /// A context on libcanberra's silent driver, or `None` where it is missing.
    fn null_context(lib: &Rc<Canberra>) -> Option<Context> {
        match Context::open(lib, "null", &[("application.id", "bi.cono.tililix.Test")]) {
            Ok(context) => Some(context),
            Err(e) if e.code == CA_ERROR_NODRIVER => {
                eprintln!("skipped: no null driver ({e})");
                None
            }
            Err(e) => panic!("the null driver failed to open: {e}"),
        }
    }

    #[test]
    fn a_missing_library_is_an_error_not_a_crash() {
        let err = Canberra::load("libtililix-no-such-canberra.so.0")
            .err()
            .expect("no such library");
        assert!(
            err.to_string().contains("libtililix-no-such-canberra.so.0"),
            "{err}"
        );
    }

    #[test]
    fn an_unknown_driver_is_refused_rather_than_replaced() {
        let Some(lib) = installed() else { return };
        let err = Context::open(&lib, "tililix-no-such-driver", &[])
            .err()
            .expect("libcanberra must not fall back to another driver");
        assert_eq!(err.code, CA_ERROR_NODRIVER, "{err}");
    }

    #[test]
    fn the_null_driver_plays_and_cancels_silently() {
        let Some(lib) = installed() else { return };
        let Some(context) = null_context(&lib) else {
            return;
        };
        context
            .change_props(&[("canberra.xdg-theme.name", "freedesktop")])
            .expect("theme");
        context
            .play(
                1,
                &[("event.id", "bell"), ("canberra.cache-control", "never")],
            )
            .expect("the null driver plays");
        context.cancel(1).expect("cancel");
    }

    #[test]
    fn a_nul_byte_is_refused_before_libcanberra_sees_it() {
        let Some(lib) = installed() else { return };
        let Some(context) = null_context(&lib) else {
            return;
        };
        let err = context
            .play(1, &[("event.id", "be\0ll")])
            .expect_err("refused");
        assert_eq!(err.code, CA_ERROR_INVALID, "{err}");
    }
}

// == thread priority ==

/// The calling thread's kernel id: the one rtkit takes and `/proc/<pid>/task/` lists.
pub(crate) fn current_tid() -> i32 {
    // SAFETY: gettid has no preconditions and cannot fail.
    unsafe { libc::gettid() }
}

/// Nice value of thread `tid` of this process (nice is per thread on Linux).
pub(crate) fn thread_nice(tid: i32) -> std::io::Result<i32> {
    let who =
        libc::id_t::try_from(tid).map_err(|_| std::io::Error::from_raw_os_error(libc::ESRCH))?;
    // SAFETY: errno is thread-local; it is cleared first because -1 is also
    // a valid nice, so only errno tells getpriority's failure apart.
    let (nice, errno) = unsafe {
        *libc::__errno_location() = 0;
        let nice = libc::getpriority(libc::PRIO_PROCESS, who);
        (nice, *libc::__errno_location())
    };
    if nice == -1 && errno != 0 {
        Err(std::io::Error::from_raw_os_error(errno))
    } else {
        Ok(nice)
    }
}

#[cfg(test)]
mod thread_priority_tests {
    use super::*;

    #[test]
    fn current_tid_is_the_id_proc_gives_this_thread() {
        std::thread::spawn(|| {
            let link = std::fs::read_link("/proc/thread-self").expect("procfs is mounted");
            let tid: i32 = link
                .file_name()
                .and_then(|n| n.to_str())
                .and_then(|n| n.parse().ok())
                .expect("/proc/thread-self points at <pid>/task/<tid>");
            assert_eq!(current_tid(), tid);
        })
        .join()
        .expect("the probe thread");
    }

    #[test]
    fn thread_nice_reads_what_setpriority_set() {
        std::thread::spawn(|| {
            let tid = current_tid();
            let before = thread_nice(tid).expect("this thread's nice");
            let target = (before + 3).min(19);
            // SAFETY: raises this thread's own nice, which needs no privilege.
            let rc = unsafe { libc::setpriority(libc::PRIO_PROCESS, tid as libc::id_t, target) };
            assert_eq!(rc, 0);
            assert_eq!(thread_nice(tid).expect("this thread's nice"), target);
        })
        .join()
        .expect("the probe thread");
    }

    #[test]
    fn a_missing_thread_has_no_nice() {
        assert!(
            thread_nice(i32::MAX).is_err(),
            "pid_max is far below i32::MAX"
        );
    }
}

// == gl texture ==

/// Wraps a finished presentation texture for GSK (id, size, R8G8B8A8_PREMULTIPLIED,
/// `sync` = raw GLsync, context). A `PresentMode::Direct` texture is declared srgb-linear:
/// GSK's GL renderer samples it, which decodes the SRGB8_ALPHA8 texels to the linear values
/// that colour state means; a download would read the encoded bytes, so only a renderer
/// sharing our context may get one. `release` runs when GDK drops it, on any thread. A size
/// GDK cannot describe (a side over `i32::MAX`) is refused: None, `release` already run.
pub(crate) fn build_gl_texture(
    context: &gdk4::GLContext,
    texture: tililix_render::types::TargetId,
    size_px: (u32, u32),
    mode: tililix_render::types::PresentMode,
    sync: usize,
    release: impl FnOnce() + Send + 'static,
) -> Option<gdk4::Texture> {
    let (Ok(width), Ok(height)) = (i32::try_from(size_px.0), i32::try_from(size_px.1)) else {
        // Clamping would describe a texture larger or smaller than the one GL holds.
        release();
        return None;
    };
    let sync: *const c_void = std::ptr::with_exposed_provenance(sync);
    let mut builder = gdk4::GLTextureBuilder::new()
        .set_context(Some(context))
        .set_id(texture.gl_name)
        .set_width(width)
        .set_height(height)
        .set_format(gdk4::MemoryFormat::R8g8b8a8Premultiplied)
        .set_sync(Some(sync));
    if mode == tililix_render::types::PresentMode::Direct {
        builder = builder.set_color_state(&gdk4::ColorState::srgb_linear());
    }
    // SAFETY: `texture.gl_name` names a complete RGBA8 or SRGB8_ALPHA8 texture of
    // `size_px` (one level, no mipmaps) in `context`'s share group, holding premultiplied
    // pixels;
    // the presenter neither draws into nor deletes it until `release` has run, and
    // `sync` is the fence of the draw that filled it, deleted only after `release`
    // hands it back.
    Some(unsafe { builder.build_with_release_func(release) })
}

#[cfg(test)]
mod gl_texture_tests {
    use super::*;
    use gdk4::prelude::*;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;
    use std::time::{Duration, Instant};
    use tililix_render::gl::paint::{FrameUniforms, Painter};
    use tililix_render::gl::targets::{PresentTexture, SceneTarget};
    use tililix_render::types::{GridId, PresentMode, SrgbAlpha};

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh gl_texture_release"]
    fn gl_texture_release_runs_when_gdk_drops_it() {
        crate::test_display::init_test_display();
        let display = gdk4::Display::default().expect("the wrapper's display");
        crate::gl_context::init(&display).expect("GL on the wrapper's display");
        let app = crate::gl_context::app_gl().expect("stored");
        app.make_current();
        let gl = app.gl();
        let size = (8, 4);
        let scene = SceneTarget::new(&gl, size).expect("scene target");
        let present = PresentTexture::new(&gl, size, 0).expect("presentation texture");
        let uniforms = FrameUniforms {
            viewport_px: size,
            grid_origin_px: (0, 0),
            cell_px: (1, 1),
            grid: GridId(0),
        };
        let blue = SrgbAlpha {
            rgb: [0, 0, 255],
            alpha: 1.0,
        };
        let painter = Painter::begin(&gl, &scene, &uniforms, blue).expect("begin");
        let (fence, _) = painter.finish(&present).expect("finish");

        let released = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&released);
        let texture = build_gl_texture(
            &app.context(),
            present.id(),
            size,
            PresentMode::FinalPass,
            fence.raw(),
            move || {
                flag.store(true, Ordering::SeqCst);
            },
        )
        .expect("a describable size");
        assert_eq!((texture.width(), texture.height()), (8, 4));
        assert!(
            !released.load(Ordering::SeqCst),
            "released while referenced"
        );

        drop(texture);
        let ctx = glib::MainContext::default();
        let deadline = Instant::now() + Duration::from_secs(1);
        while !released.load(Ordering::SeqCst) && Instant::now() < deadline {
            ctx.iteration(false);
        }
        assert!(
            released.load(Ordering::SeqCst),
            "dropping the texture runs the release"
        );

        app.make_current();
        gl.delete_fence(fence);
        present.delete(&gl);
        scene.delete(&gl);
    }

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh gl_texture_oversized"]
    fn gl_texture_oversized_is_refused_and_released() {
        crate::test_display::init_test_display();
        let display = gdk4::Display::default().expect("the wrapper's display");
        crate::gl_context::init(&display).expect("GL on the wrapper's display");
        let app = crate::gl_context::app_gl().expect("stored");
        let id = tililix_render::types::TargetId {
            gl_name: 1,
            slot: 0,
        };
        for size in [(u32::MAX, 4), (8, 1 << 31)] {
            let released = Arc::new(AtomicBool::new(false));
            let flag = Arc::clone(&released);
            let texture = build_gl_texture(
                &app.context(),
                id,
                size,
                PresentMode::FinalPass,
                0,
                move || {
                    flag.store(true, Ordering::SeqCst);
                },
            );
            assert!(texture.is_none(), "{size:?} was clamped into a texture");
            assert!(
                released.load(Ordering::SeqCst),
                "{size:?}: the refused texture is handed back"
            );
        }
    }

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh gl_texture_color_state"]
    fn gl_texture_color_state_follows_the_present_mode() {
        crate::test_display::init_test_display();
        let display = gdk4::Display::default().expect("the wrapper's display");
        crate::gl_context::init(&display).expect("GL on the wrapper's display");
        let app = crate::gl_context::app_gl().expect("stored");
        app.make_current();
        let gl = app.gl();
        let size = (8, 4);
        for (mode, expected) in [
            (PresentMode::FinalPass, gdk4::ColorState::srgb()),
            (PresentMode::Direct, gdk4::ColorState::srgb_linear()),
        ] {
            let present = PresentTexture::with_mode(&gl, size, 0, mode).expect("texture");
            let texture = build_gl_texture(&app.context(), present.id(), size, mode, 0, || {})
                .expect("a describable size");
            assert!(
                texture.color_state() == expected,
                "{mode:?}: wrong colour state"
            );
            drop(texture);
            app.make_current();
            present.delete(&gl);
        }
    }
}

// == fontconfig ==

/// Fontconfig and PangoFT2 entry points. The binary reaches both libraries only through
/// Pango, and no sys crate declares them, so they are linked here by name.
mod fontconfig_sys {
    use std::ffi::{c_int, c_void};

    #[link(name = "fontconfig")]
    extern "C" {
        /// The current config, loading the default one on first use; owned by Fontconfig.
        pub(super) fn FcConfigGetCurrent() -> *mut c_void;
        /// Loads the configuration again and makes it current; FcFalse keeps the old one.
        pub(super) fn FcInitReinitialize() -> c_int;
    }

    #[link(name = "pangoft2-1.0")]
    extern "C" {
        /// Clears a PangoFcFontMap's caches, so its next lookup reads the current config.
        pub(super) fn pango_fc_font_map_config_changed(fcfontmap: *mut c_void);
    }
}

/// The current FcConfig's address as an identity token (never dereferenced).
pub(crate) fn fc_current_config() -> usize {
    // SAFETY: no preconditions; Fontconfig is thread-safe and the pointer is only compared.
    unsafe { fontconfig_sys::FcConfigGetCurrent() }.addr()
}

/// `FcInitReinitialize()`; false when fontconfig refused.
pub(crate) fn fc_reinitialize() -> bool {
    // SAFETY: no preconditions; on failure Fontconfig keeps the current config.
    unsafe { fontconfig_sys::FcInitReinitialize() != 0 }
}

/// `pango_fc_font_map_config_changed` when `map` is a PangoFcFontMap; otherwise nothing.
pub(crate) fn fc_font_map_config_changed(map: &pango::FontMap) {
    use glib::prelude::ObjectExt;
    use glib::translate::ToGlibPtr;
    // Unregistered means no Fontconfig font map was ever made, so `map` is not one.
    let Some(fc_map) = glib::Type::from_name("PangoFcFontMap") else {
        return;
    };
    if !map.type_().is_a(fc_map) {
        return;
    }
    let raw = ToGlibPtr::<*mut pango::ffi::PangoFontMap>::to_glib_none(map).0;
    // SAFETY: `raw` is a live PangoFcFontMap (type checked above) borrowed from `map` for the
    // call; the function only clears its caches and keeps no reference.
    unsafe { fontconfig_sys::pango_fc_font_map_config_changed(raw.cast()) }
}

#[cfg(test)]
mod fontconfig_tests {
    use super::*;

    #[test]
    fn the_current_config_is_stable_without_a_reload() {
        let first = fc_current_config();
        assert_ne!(first, 0, "Fontconfig loaded a configuration");
        assert_eq!(fc_current_config(), first);
    }

    #[test]
    fn a_pango_cairo_map_is_a_fontconfig_map() {
        use glib::prelude::ObjectExt;
        use pango::prelude::*;
        let map = pangocairo::FontMap::new();
        let fc_map = glib::Type::from_name("PangoFcFontMap").expect("registered with the map");
        assert!(map.type_().is_a(fc_map), "the cache clear would be skipped");
        fc_font_map_config_changed(&map);
        let ctx = map.create_context();
        assert!(
            ctx.load_font(&pango::FontDescription::from_string("monospace 11"))
                .is_some(),
            "the map still resolves fonts after its caches were cleared"
        );
    }
}
