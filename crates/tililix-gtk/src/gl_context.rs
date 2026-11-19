//! The app-wide GL context: one `GdkGLContext` shared by every pane of every
//! window, its `Gl` function table and the main thread's `FontSystem`.
//!
//! `Application::startup` calls [`init`] before the first window. Without
//! OpenGL 3.3 or OpenGL ES 3.0 the instance shows one alert and exits 1. A
//! real context loss rebuilds everything on a fresh context once; a second
//! loss within 10 s is fatal. Everything here is main-thread only.

use std::cell::{Cell, RefCell, RefMut};
use std::marker::PhantomData;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gdk4::prelude::*;
use gtk4::prelude::*;
use libadwaita::prelude::*;
use tililix_i18n::{gettext, gettext_f};
use tililix_render::font::system::FontSystem;
use tililix_render::gl::{Gl, GlApi};
use tililix_render::shader::library::ShaderLibrary;
use tililix_render::types::GlError;

/// The requirement, for the log line only (the alert words it per cause).
// i18n-ignore: log line only
const REQUIREMENT: &str = "Tililix needs OpenGL 3.3 or OpenGL ES 3.0";
/// The command that starts Tililix without custom shaders.
const NO_SHADERS_COMMAND: &str = "tililix --no-shaders";

/// A second context loss within this window is fatal.
const LOSS_WINDOW: Duration = Duration::from_secs(10);

/// What a context loss led to: everything rebuilt on a fresh context, or the alert and exit 1.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LossAction {
    Recreated,
    Fatal,
}

/// Why no usable GL context exists; shown once, then the process exits 1.
#[derive(Debug, thiserror::Error)]
pub(crate) enum GlUnavailable {
    #[error("cannot create a GL context: {0}")]
    Create(String),
    #[error("cannot realize the GL context: {0}")]
    Realize(String),
    #[error(transparent)]
    Load(#[from] GlError),
}

impl GlUnavailable {
    /// The alert body: why, in the session language, then, when `shaders_ran`, a blank line
    /// and how to start without shaders.
    pub(crate) fn user_message(&self, shaders_ran: bool) -> String {
        let message = match self {
            Self::Create(e) => gettext_f(
                // Translators: [dialog-body] OpenGL Unavailable alert. Tililix cannot draw without OpenGL; keep "OpenGL 3.3" and "OpenGL ES 3.0" as written. {detail}: the system's error, in English, e.g. `GL support disabled via GDK_DISABLE`.
                "Tililix needs OpenGL 3.3 or OpenGL ES 3.0; this display offers no OpenGL context ({detail}).",
                &[("detail", e)],
            ),
            Self::Realize(e) => gettext_f(
                // Translators: [dialog-body] OpenGL Unavailable alert. Tililix cannot draw without OpenGL; keep "OpenGL 3.3" and "OpenGL ES 3.0" as written. {detail}: the system's error, in English, e.g. `unable to create a GL context`.
                "Tililix needs OpenGL 3.3 or OpenGL ES 3.0; this display's OpenGL context failed to start ({detail}).",
                &[("detail", e)],
            ),
            Self::Load(GlError::Version { found }) => gettext_f(
                // Translators: [dialog-body] OpenGL Unavailable alert. The display offers an OpenGL version too old for Tililix; keep "OpenGL 3.3" and "OpenGL ES 3.0" as written. {found}: the version the display offers, e.g. `OpenGL ES 2.0`.
                "Tililix needs OpenGL 3.3 or OpenGL ES 3.0; this display offers {found}.",
                &[("found", found)],
            ),
            Self::Load(GlError::Load(library)) => gettext_f(
                // Translators: [dialog-body] OpenGL Unavailable alert. A system library is missing; keep "OpenGL 3.3" and "OpenGL ES 3.0" as written. {library}: a library file name, e.g. `libepoxy.so.0`.
                "Tililix needs OpenGL 3.3 or OpenGL ES 3.0; {library} could not be loaded.",
                &[("library", library)],
            ),
            Self::Load(GlError::MissingSymbol(name)) => gettext_f(
                // Translators: [dialog-body] OpenGL Unavailable alert. The display's OpenGL lacks a function Tililix needs; keep "OpenGL 3.3" and "OpenGL ES 3.0" as written. {symbol}: an OpenGL function name, e.g. `glBlitFramebuffer`.
                "Tililix needs OpenGL 3.3 or OpenGL ES 3.0; this display's OpenGL lacks {symbol}.",
                &[("symbol", name)],
            ),
            Self::Load(GlError::ContextLost) => gettext(
                // Translators: [dialog-body] OpenGL Unavailable alert. The graphics context failed twice in a row; keep "OpenGL 3.3" and "OpenGL ES 3.0" as written.
                "Tililix needs OpenGL 3.3 or OpenGL ES 3.0; the OpenGL context was lost twice within 10 seconds.",
            ),
            Self::Load(other) => gettext_f(
                // Translators: [dialog-body] OpenGL Unavailable alert. The display's OpenGL reported an error; keep "OpenGL 3.3" and "OpenGL ES 3.0" as written. {detail}: the graphics error, in English, e.g. `GL error 0x0505`.
                "Tililix needs OpenGL 3.3 or OpenGL ES 3.0; this display's OpenGL failed: {detail}.",
                &[("detail", other)],
            ),
        };
        if shaders_ran {
            let hint = gettext_f(
                // Translators: [dialog-body] OpenGL Unavailable alert, second paragraph. Tells how to start without custom shaders. {command}: the command to type, never translated, e.g. `tililix --no-shaders`.
                "A custom shader may have caused this. To start Tililix without shaders, run: {command}",
                &[("command", &NO_SHADERS_COMMAND)],
            );
            format!("{message}\n\n{hint}")
        } else {
            message
        }
    }
}

/// The shader dialect of a realized context; desktop GL below 3.3 and GLES below 3.0 are refused.
fn dialect(api: gdk4::GLAPI, version: (i32, i32)) -> Result<GlApi, GlUnavailable> {
    let (major, minor) = version;
    if api.contains(gdk4::GLAPI::GLES) {
        if version >= (3, 0) {
            return Ok(GlApi::Gles30);
        }
        return Err(GlError::Version {
            // i18n-ignore: product name and version
            found: format!("OpenGL ES {major}.{minor}"),
        }
        .into());
    }
    if version >= (3, 3) {
        return Ok(GlApi::Gl33Core);
    }
    Err(GlError::Version {
        // i18n-ignore: product name and version
        found: format!("OpenGL {major}.{minor}"),
    }
    .into())
}

/// What `init` logs, once, when the display gave GLES: some custom shaders need desktop GL.
fn gles_warning(api: GlApi, version: (u32, u32)) -> Option<String> {
    (api == GlApi::Gles30).then(|| {
        format!(
            // i18n-ignore: log line only
            "desktop OpenGL is not available on this display; using OpenGL ES {}.{} \
             — some custom shaders may not compile",
            version.0, version.1
        )
    })
}

/// Remembers the last context loss so a second one within `LOSS_WINDOW` is fatal.
#[derive(Debug, Default)]
struct LossClock {
    last: Option<Instant>,
}

impl LossClock {
    /// `Recreated` and remembered, or `Fatal` when the previous loss is under 10 s old.
    fn note(&mut self, now: Instant) -> LossAction {
        match self.last {
            Some(last) if now.duration_since(last) < LOSS_WINDOW => LossAction::Fatal,
            _ => {
                self.last = Some(now);
                LossAction::Recreated
            }
        }
    }
}

thread_local! {
    /// The app's GL state, set once by `init` on the main thread.
    static APP_GL: RefCell<Option<Rc<AppGl>>> = const { RefCell::new(None) };
    /// The alert shows once per process, however many failures report it.
    static ALERT_SHOWN: Cell<bool> = const { Cell::new(false) };
    /// A frame ran through a custom shader in this process.
    static SHADERS_RAN: Cell<bool> = const { Cell::new(false) };
}

/// The app-wide GdkGLContext (allowed APIs GL|GLES, required version 3.0, realized; desktop
/// GL below 3.3 refused), its `Gl` and the main thread's `FontSystem`. Main thread only.
pub(crate) struct AppGl {
    display: gdk4::Display,
    context: RefCell<gdk4::GLContext>,
    gl: RefCell<Rc<Gl>>,
    generation: Cell<u64>,
    fonts: RefCell<FontSystem>,
    /// Custom-shader programs, app-wide; forgotten (never deleted) when the context is lost.
    shaders: RefCell<ShaderLibrary>,
    losses: RefCell<LossClock>,
    fatal: Cell<bool>,
    surfaces: RefCell<Vec<glib::WeakRef<crate::pane_surface::PaneSurface>>>,
    _not_send: PhantomData<*const ()>,
}

impl AppGl {
    /// Every GL entry point calls it first; debug builds assert the context is current.
    pub(crate) fn make_current(&self) {
        let context = self.context.borrow();
        context.make_current();
        debug_assert_eq!(
            gdk4::GLContext::current().as_ref(),
            Some(&*context),
            "the app GL context did not become current"
        );
    }

    /// Owned: a recreation replaces it.
    pub(crate) fn context(&self) -> gdk4::GLContext {
        self.context.borrow().clone()
    }

    /// The current function table; replaced by a recreation, so callers never keep it.
    pub(crate) fn gl(&self) -> Rc<Gl> {
        Rc::clone(&self.gl.borrow())
    }

    /// A loss was fatal: the context is dead for good, nothing may draw on it again, and the
    /// alert is (or is being) shown.
    pub(crate) fn is_fatal(&self) -> bool {
        self.fatal.get()
    }

    /// Bumped by each context recreation; presenters compare it before every GL use.
    pub(crate) fn generation(&self) -> u64 {
        self.generation.get()
    }

    /// The main thread's font owner; release the borrow before anything that renders.
    pub(crate) fn fonts(&self) -> RefMut<'_, FontSystem> {
        self.fonts.borrow_mut()
    }

    /// The app's shader programs. The context must be current for every call taking a `Gl`;
    /// never call one that compiles, polls or releases inside a frame. Release the borrow
    /// before anything that renders.
    pub(crate) fn shaders(&self) -> RefMut<'_, ShaderLibrary> {
        self.shaders.borrow_mut()
    }

    /// Weakly registered surfaces are redrawn after a recreation. Idempotent; called only by
    /// `PaneSurface::new`.
    pub(crate) fn register_surface(&self, surface: &crate::pane_surface::PaneSurface) {
        let mut surfaces = self.surfaces.borrow_mut();
        surfaces.retain(|weak| weak.upgrade().is_some());
        if surfaces
            .iter()
            .any(|weak| weak.upgrade().as_ref() == Some(surface))
        {
            return;
        }
        surfaces.push(surface.downgrade());
    }

    /// Queues a draw on every live registered surface from an idle callback: a loss is often
    /// seen inside a surface's `snapshot()`, where GTK drops a draw queued on that surface and
    /// on the siblings drawn before it, leaving an idle pane on a texture of the dead context.
    fn redraw_surfaces(&self) {
        let surfaces = self.surfaces.borrow().clone();
        glib::idle_add_local_once(move || {
            for surface in surfaces.iter().filter_map(glib::WeakRef::upgrade) {
                surface.queue_draw();
            }
        });
    }

    /// Real loss: creates and realizes a fresh GdkGLContext on the display, loads a new `Gl`,
    /// feeds `set_max_texture_size`, bumps the generation (atlases re-upload in full, panes
    /// rebuild) and queues a draw on every registered surface once the main loop is idle.
    /// Fatal on a second loss within 10 s or when recreation fails; a fatal loss is latched
    /// and logged once. Shader chains are forgotten and recompile from their kept sources.
    pub(crate) fn note_context_loss(&self) -> LossAction {
        self.note_context_loss_with(Gl::load)
    }

    /// [`Self::note_context_loss`] with the symbol loader injected (failure-path tests).
    fn note_context_loss_with(
        &self,
        load: impl FnOnce(GlApi) -> Result<Gl, GlError>,
    ) -> LossAction {
        if self.fatal.get() {
            return LossAction::Fatal;
        }
        // Whatever comes next, no program of this context is ever used again: forget the
        // handles without a GL call; live chains restart on the fresh context at a poll.
        self.shaders.borrow_mut().context_lost();
        if self.losses.borrow_mut().note(Instant::now()) == LossAction::Fatal {
            log::error!("the GL context was lost twice within 10 seconds");
            self.fatal.set(true);
            return LossAction::Fatal;
        }
        let fresh = create_context(&self.display).and_then(|(context, api)| {
            let gl = load_on(&context, api, load)?;
            Ok((context, gl))
        });
        match fresh {
            Ok((context, gl)) => {
                self.fonts
                    .borrow_mut()
                    .set_max_texture_size(gl.caps().max_texture_size);
                *self.context.borrow_mut() = context;
                *self.gl.borrow_mut() = Rc::new(gl);
                self.generation.set(self.generation.get() + 1);
                self.redraw_surfaces();
                crate::shaders::resume_after_context_loss();
                LossAction::Recreated
            }
            Err(e) => {
                log::error!("cannot recreate the GL context after a loss: {e}");
                self.fatal.set(true);
                LossAction::Fatal
            }
        }
    }
}

/// A realized context on `display` and its shader dialect.
fn create_context(display: &gdk4::Display) -> Result<(gdk4::GLContext, GlApi), GlUnavailable> {
    let context = display
        .create_gl_context()
        .map_err(|e| GlUnavailable::Create(e.message().to_owned()))?;
    context.set_allowed_apis(gdk4::GLAPI::GL | gdk4::GLAPI::GLES);
    // GDK applies one required version to whichever API it picks: ask for the
    // GLES floor here and refuse desktop GL below 3.3 once the API is known.
    context.set_required_version(3, 0);
    context
        .realize()
        .map_err(|e| GlUnavailable::Realize(e.message().to_owned()))?;
    let api = dialect(context.api(), context.version())?;
    Ok((context, api))
}

/// Makes `context` current and loads its function table through `load`.
fn load_on(
    context: &gdk4::GLContext,
    api: GlApi,
    load: impl FnOnce(GlApi) -> Result<Gl, GlError>,
) -> Result<Gl, GlUnavailable> {
    context.make_current();
    let gl = load(api)?;
    let caps = gl.caps();
    log::info!(
        "OpenGL: {:?} {}.{} on {} ({})",
        caps.api,
        caps.version.0,
        caps.version.1,
        caps.renderer,
        caps.vendor
    );
    Ok(gl)
}

/// Before the first window; stores the AppGl thread-locally and calls
/// `set_max_texture_size`. Idempotent: Ok(()) when already initialised.
pub(crate) fn init(display: &gdk4::Display) -> Result<(), GlUnavailable> {
    init_with(display, Gl::load)
}

/// [`init`] with the symbol loader injected (failure-path tests).
fn init_with(
    display: &gdk4::Display,
    load: impl FnOnce(GlApi) -> Result<Gl, GlError>,
) -> Result<(), GlUnavailable> {
    if app_gl().is_some() {
        return Ok(());
    }
    let (context, api) = create_context(display)?;
    let gl = load_on(&context, api, load)?;
    if let Some(warning) = gles_warning(gl.caps().api, gl.caps().version) {
        log::warn!("{warning}");
    }
    let mut fonts = FontSystem::new();
    fonts.set_max_texture_size(gl.caps().max_texture_size);
    let shaders = ShaderLibrary::new(gl.caps());
    let app = AppGl {
        display: display.clone(),
        context: RefCell::new(context),
        gl: RefCell::new(Rc::new(gl)),
        generation: Cell::new(0),
        fonts: RefCell::new(fonts),
        shaders: RefCell::new(shaders),
        losses: RefCell::new(LossClock::default()),
        fatal: Cell::new(false),
        surfaces: RefCell::new(Vec::new()),
        _not_send: PhantomData,
    };
    APP_GL.with(|slot| *slot.borrow_mut() = Some(Rc::new(app)));
    Ok(())
}

/// The app's GL state; `None` before `init` succeeded (or after it failed).
pub(crate) fn app_gl() -> Option<Rc<AppGl>> {
    APP_GL.with(|slot| slot.borrow().clone())
}

/// After `run` returns: drops the app's GL state (so the shader worker's join) while GDK and
/// EGL are alive and no exit handler has started; the windows are gone.
pub(crate) fn drop_app_gl() {
    drop(APP_GL.with(RefCell::take));
}

/// A frame is about to render through a custom shader (the presenter, before every shaded
/// frame, whatever its outcome): from now on the fatal-loss alert names custom shaders.
pub(crate) fn note_shaders_ran() {
    SHADERS_RAN.with(|ran| ran.set(true));
}

/// A frame ever rendered through a custom shader in this process.
pub(crate) fn shaders_ran() -> bool {
    SHADERS_RAN.with(Cell::get)
}

/// Once per process: log::error!, one Adw alert with Quit; every call marks the run for
/// exit status 1.
pub(crate) fn show_unavailable(app: &crate::application::Application, err: &GlUnavailable) {
    app.set_gl_unavailable();
    if ALERT_SHOWN.with(|shown| shown.replace(true)) {
        return;
    }
    log::error!("{err}; {REQUIREMENT}");
    let alert = libadwaita::AlertDialog::new(
        // Translators: [dialog-heading] OpenGL Unavailable alert. Tililix cannot start on this display. Max 40 chars.
        Some(&gettext("OpenGL Unavailable")),
        Some(&err.user_message(shaders_ran())),
    );
    // Translators: [dialog-response, mnemonic] OpenGL Unavailable alert. Quits Tililix; keep exactly one underscore before the access key.
    alert.add_response("quit", &gettext("_Quit"));
    alert.set_default_response(Some("quit"));
    alert.set_close_response("quit");
    // No window holds the application while the alert is the only one.
    let hold = RefCell::new(Some(app.hold()));
    let app_weak = app.downgrade();
    alert.connect_response(None, move |_, _| {
        drop(hold.borrow_mut().take());
        if let Some(app) = app_weak.upgrade() {
            app.quit();
        }
    });
    alert.present(app.active_window().as_ref());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn after_shaders_ran_the_alert_says_how_to_start_without_them() {
        let lost = GlUnavailable::Load(GlError::ContextLost);
        assert_eq!(
            lost.user_message(true),
            "Tililix needs OpenGL 3.3 or OpenGL ES 3.0; the OpenGL context was lost twice within \
             10 seconds.\n\nA custom shader may have caused this. To start Tililix without \
             shaders, run: tililix --no-shaders"
        );
        assert!(!lost.user_message(false).contains("--no-shaders"));
    }

    #[test]
    fn gles_warning_names_the_es_version() {
        assert_eq!(
            gles_warning(GlApi::Gles30, (3, 2)).as_deref(),
            Some(
                "desktop OpenGL is not available on this display; using OpenGL ES 3.2 \
                 — some custom shaders may not compile"
            )
        );
        assert_eq!(gles_warning(GlApi::Gl33Core, (4, 6)), None);
    }

    #[test]
    fn the_message_names_the_requirement_and_what_the_display_offers() {
        let old = GlUnavailable::Load(GlError::Version {
            found: "OpenGL ES 2.0".into(),
        });
        assert_eq!(
            old.user_message(false),
            "Tililix needs OpenGL 3.3 or OpenGL ES 3.0; this display offers OpenGL ES 2.0."
        );
        let none = GlUnavailable::Create("GL support disabled via GDK_DISABLE".into());
        assert_eq!(
            none.user_message(false),
            "Tililix needs OpenGL 3.3 or OpenGL ES 3.0; this display offers no OpenGL \
             context (GL support disabled via GDK_DISABLE)."
        );
        let epoxy = GlUnavailable::Load(GlError::Load("libepoxy.so.0".into()));
        assert!(
            epoxy
                .user_message(false)
                .ends_with("; libepoxy.so.0 could not be loaded."),
            "{}",
            epoxy.user_message(false)
        );
    }

    #[test]
    fn an_injected_failing_loader_becomes_a_missing_symbol_message() {
        let err = Gl::load_with(GlApi::Gles30, &mut |_| std::ptr::null())
            .err()
            .expect("no symbol resolves");
        assert!(matches!(err, GlError::MissingSymbol(_)), "{err:?}");
        let message = GlUnavailable::from(err).user_message(false);
        assert!(message.starts_with(REQUIREMENT), "{message}");
        assert!(message.contains("this display's OpenGL lacks"), "{message}");
    }

    #[test]
    fn the_dialect_follows_the_api_and_refuses_old_versions() {
        use gdk4::GLAPI;
        assert_eq!(dialect(GLAPI::GLES, (3, 0)).ok(), Some(GlApi::Gles30));
        assert_eq!(dialect(GLAPI::GLES, (3, 2)).ok(), Some(GlApi::Gles30));
        assert_eq!(dialect(GLAPI::GL, (3, 3)).ok(), Some(GlApi::Gl33Core));
        assert_eq!(dialect(GLAPI::GL, (4, 6)).ok(), Some(GlApi::Gl33Core));
        let gles2 = dialect(GLAPI::GLES, (2, 0)).expect_err("GLES 2 is refused");
        assert!(
            gles2.user_message(false).contains("offers OpenGL ES 2.0"),
            "{gles2}"
        );
        let gl32 = dialect(GLAPI::GL, (3, 2)).expect_err("GL 3.2 is refused");
        assert!(
            gl32.user_message(false).contains("offers OpenGL 3.2"),
            "{gl32}"
        );
    }

    #[test]
    fn a_second_loss_within_ten_seconds_is_fatal() {
        let t0 = Instant::now();
        let mut close = LossClock::default();
        assert_eq!(close.note(t0), LossAction::Recreated);
        assert_eq!(close.note(t0 + Duration::from_secs(9)), LossAction::Fatal);

        let mut spaced = LossClock::default();
        assert_eq!(spaced.note(t0), LossAction::Recreated);
        assert_eq!(spaced.note(t0 + LOSS_WINDOW), LossAction::Recreated);
        assert_eq!(
            spaced.note(t0 + LOSS_WINDOW + Duration::from_secs(1)),
            LossAction::Fatal
        );
    }

    /// The GL backend GDK really created `context` on: `glx` or `egl`, by the GType name of
    /// its X11 context class (`GdkX11GLContextGLX` / `GdkX11GLContextEGL`).
    fn backend_of(context: &gdk4::GLContext) -> &'static str {
        let name = glib::prelude::ObjectExt::type_(context).name();
        if name.ends_with("GLX") {
            "glx"
        } else if name.ends_with("EGL") {
            "egl"
        } else {
            panic!("an unexpected GDK GL context class: {name}")
        }
    }

    /// Fails when `GDK_DISABLE` switches one backend off (`egl` pins GLX, `glx` pins EGL) and
    /// GDK did not end on the other one.
    fn assert_pinned_backend_used(used: &str) {
        let disabled = std::env::var("GDK_DISABLE").unwrap_or_default();
        for (off, expected) in [("egl", "glx"), ("glx", "egl")] {
            let named = disabled
                .split([',', ':', ' ', ';', '\t'])
                .any(|token| token.eq_ignore_ascii_case(off));
            assert!(
                !named || used == expected,
                "GDK_DISABLE={off} pins {expected} but GDK used {used}"
            );
        }
    }

    /// The wrapper script runs this first: GDK gets a GL context on the private Xvfb.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh xvfb_has_gl"]
    fn xvfb_has_gl() {
        crate::test_display::init_test_display();
        let display = gdk4::Display::default().expect("the wrapper's display");
        init(&display).unwrap_or_else(|e| panic!("{}", e.user_message(false)));
        let app = app_gl().expect("init stores the AppGl");
        let gl = app.gl();
        let caps = gl.caps();
        let backend = backend_of(&app.context());
        println!(
            "xvfb_has_gl: backend={backend} {:?} {}.{} renderer={} vendor={}",
            caps.api, caps.version.0, caps.version.1, caps.renderer, caps.vendor
        );
        assert_pinned_backend_used(backend);
        assert!(
            caps.is_software(),
            "LIBGL_ALWAYS_SOFTWARE=1 should give llvmpipe, got {}",
            caps.renderer
        );
        app.make_current();
        assert_eq!(gdk4::GLContext::current(), Some(app.context()));
        assert_eq!(app.generation(), 0);
        init(&display).expect("a second init is a no-op");
        assert!(Rc::ptr_eq(&app, &app_gl().expect("still stored")));
    }

    /// The shader worker's context: made sharing GDK's context while it is current, then made
    /// current on another thread with every entry point the renderer needs (EGL on X11, absent
    /// under GLX; Wayland is checked in a hand-over build).
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh shader_worker_context"]
    fn shader_worker_context_shares_gdks() {
        crate::test_display::init_test_display();
        let display = gdk4::Display::default().expect("the wrapper's display");
        init(&display).unwrap_or_else(|e| panic!("{}", e.user_message(false)));
        let app = app_gl().expect("init stores the AppGl");
        app.make_current();
        let gl = app.gl();
        let backend = backend_of(&app.context());
        assert_pinned_backend_used(backend);
        let glx = backend == "glx";
        match gl.probe_shared_context() {
            Ok(renderer) => assert_eq!(
                renderer,
                gl.caps().renderer,
                "the worker runs on the app's driver"
            ),
            // The worker is raw EGL: under GLX shaders compile on the main thread.
            Err(e) if glx => println!(
                "shader_worker_context: no worker on the GLX context ({e}); shaders run on the main thread"
            ),
            Err(e) => panic!("no shader worker context on GDK's: {e}"),
        }
    }

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh init_with_a_failing_loader"]
    fn init_with_a_failing_loader_stores_nothing() {
        crate::test_display::init_test_display_without_gl();
        let display = gdk4::Display::default().expect("the wrapper's display");
        let err = init_with(&display, |api| {
            Gl::load_with(api, &mut |_| std::ptr::null())
        })
        .expect_err("no symbol resolves");
        assert!(
            matches!(err, GlUnavailable::Load(GlError::MissingSymbol(_))),
            "{err:?}"
        );
        assert!(app_gl().is_none(), "a failed init stores nothing");
    }

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh context_loss_recreates"]
    fn context_loss_recreates_on_a_fresh_context_once_then_is_fatal() {
        crate::test_display::init_test_display();
        let display = gdk4::Display::default().expect("the wrapper's display");
        init(&display).expect("GL on the wrapper's display");
        let app = app_gl().expect("stored");
        let (context, gl) = (app.context(), app.gl());

        assert_eq!(app.note_context_loss(), LossAction::Recreated);
        assert_eq!(app.generation(), 1);
        assert_ne!(app.context(), context, "a fresh GdkGLContext");
        assert!(!Rc::ptr_eq(&gl, &app.gl()), "a fresh Gl");
        app.make_current();
        assert_eq!(gdk4::GLContext::current(), Some(app.context()));

        assert_eq!(app.note_context_loss(), LossAction::Fatal);
        assert_eq!(app.generation(), 1, "a fatal loss rebuilds nothing");
        assert!(app.is_fatal(), "a fatal loss is latched");
    }

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh a_failed_recreation"]
    fn a_failed_recreation_is_fatal() {
        crate::test_display::init_test_display();
        let display = gdk4::Display::default().expect("the wrapper's display");
        init(&display).expect("GL on the wrapper's display");
        let app = app_gl().expect("stored");
        let action =
            app.note_context_loss_with(|api| Gl::load_with(api, &mut |_| std::ptr::null()));
        assert_eq!(action, LossAction::Fatal);
        assert_eq!(app.generation(), 0);
        assert!(app.is_fatal(), "a failed recreation is latched");
        assert_eq!(
            app.note_context_loss(),
            LossAction::Fatal,
            "nothing is recreated once fatal"
        );
        assert_eq!(app.generation(), 0);
    }

    /// Set in the child process only; the child test does nothing without it.
    const ALERT_CHILD_VAR: &str = "TILILIX_TEST_GL_ALERT_CHILD";

    /// A real instance without GL (GDK_DISABLE=gl, in a child process): one alert, then exit 1.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh gl_unavailable_alert"]
    fn gl_unavailable_alert_exits_1() {
        crate::test_display::init_test_display();
        let exe = std::env::current_exe().expect("the test binary");
        let out = std::process::Command::new(exe)
            .args([
                "--ignored",
                "--exact",
                "--nocapture",
                "--test-threads=1",
                "gl_context::tests::gl_unavailable_alert_child",
            ])
            .env(ALERT_CHILD_VAR, "1")
            .env("GDK_DISABLE", "gl")
            .env("TILILIX_APP_ID", "bi.cono.tililix.GlAlertTest")
            // gtk-test.sh provides no private bus: keep the child off the session's.
            .env("DBUS_SESSION_BUS_ADDRESS", "unix:path=/nonexistent")
            .output()
            .expect("spawn the child");
        let stdout = String::from_utf8_lossy(&out.stdout);
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            stdout.contains(
                "alert: Tililix needs OpenGL 3.3 or OpenGL ES 3.0; \
                 this display offers no OpenGL context"
            ),
            "stdout:\n{stdout}\nstderr:\n{stderr}"
        );
        assert_eq!(
            out.status.code(),
            Some(1),
            "stdout:\n{stdout}\nstderr:\n{stderr}"
        );
    }

    /// Runs the application in the child process, closes the alert once it shows, exits
    /// with the status `main` would return.
    #[test]
    #[ignore = "child of gl_unavailable_alert_exits_1; passes at once when run alone"]
    fn gl_unavailable_alert_child() {
        if std::env::var_os(ALERT_CHILD_VAR).is_none() {
            return;
        }
        crate::test_display::init_test_display_without_gl();
        let app = crate::application::Application::new(gio::ApplicationFlags::NON_UNIQUE);
        let mut attempts = 0_u32;
        glib::timeout_add_local(Duration::from_millis(50), move || {
            attempts += 1;
            if let Some(alert) = gtk4::Window::list_toplevels().iter().find_map(find_alert) {
                println!("alert: {}", alert.body());
                alert.close();
                return glib::ControlFlow::Break;
            }
            if attempts > 200 {
                println!("no alert within 10 s");
                std::process::exit(3);
            }
            glib::ControlFlow::Continue
        });
        let code = app.run_with_args(&["tililix"]);
        std::process::exit(i32::from(crate::exit_status(&app, code)));
    }

    /// Set in the child process only; the child test does nothing without it.
    const LOSS_CHILD_VAR: &str = "TILILIX_TEST_GL_LOSS_CHILD";

    /// A real instance whose pane meets two context losses in a row (in a child process):
    /// the second is fatal, so one alert, then exit 1.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh a_second_context_loss_alerts"]
    fn a_second_context_loss_alerts_and_exits_1() {
        crate::test_display::init_test_display();
        let home = std::env::temp_dir().join(format!("tililix-loss-{}", std::process::id()));
        std::fs::create_dir_all(&home).expect("scratch dir");
        let exe = std::env::current_exe().expect("the test binary");
        let out = std::process::Command::new(exe)
            .args([
                "--ignored",
                "--exact",
                "--nocapture",
                "--test-threads=1",
                "gl_context::tests::a_second_context_loss_child",
            ])
            .env(LOSS_CHILD_VAR, "1")
            .env("TILILIX_APP_ID", "bi.cono.tililix.GlLossTest")
            // gtk-test.sh provides no private bus: keep the child off the session's.
            .env("DBUS_SESSION_BUS_ADDRESS", "unix:path=/nonexistent")
            // A real instance reads and writes its config and state: never the user's.
            .env("XDG_CONFIG_HOME", home.join("config"))
            .env("XDG_DATA_HOME", home.join("data"))
            .env("XDG_STATE_HOME", home.join("state"))
            .env("XDG_CACHE_HOME", home.join("cache"))
            .env("SHELL", "/bin/sh")
            .output()
            .expect("spawn the child");
        let _ = std::fs::remove_dir_all(&home);
        let stdout = String::from_utf8_lossy(&out.stdout);
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            stdout.contains(
                "alert: Tililix needs OpenGL 3.3 or OpenGL ES 3.0; \
                 the OpenGL context was lost twice within 10 seconds."
            ),
            "stdout:\n{stdout}\nstderr:\n{stderr}"
        );
        assert_eq!(
            out.status.code(),
            Some(1),
            "stdout:\n{stdout}\nstderr:\n{stderr}"
        );
    }

    /// Runs the application in the child process with one extra pane whose renderer reports
    /// a lost context twice; closes the alert once it shows and exits with `main`'s status.
    #[test]
    #[ignore = "child of a_second_context_loss_alerts_and_exits_1; passes at once when run alone"]
    fn a_second_context_loss_child() {
        use crate::presenter::test_support::{clear_presenter, fail_next_render, keyed, params};
        use crate::presenter::Presenter;
        use tililix_render::types::{RenderError, SrgbAlpha};

        if std::env::var_os(LOSS_CHILD_VAR).is_none() {
            return;
        }
        crate::test_display::init_test_display_without_gl();
        let app = crate::application::Application::new(gio::ApplicationFlags::NON_UNIQUE);
        let red = SrgbAlpha {
            rgb: [255, 0, 0],
            alpha: 1.0,
        };
        let snap = Rc::new(RefCell::new(keyed(0)));
        let mut pane: Option<(gtk4::Window, crate::pane_surface::PaneSurface)> = None;
        let mut step = 0_u32;
        let mut attempts = 0_u32;
        let lost = || RenderError::Gl(GlError::ContextLost);
        glib::timeout_add_local(Duration::from_millis(50), move || {
            attempts += 1;
            if attempts > 400 {
                println!("stuck at step {step} for 20 s");
                std::process::exit(3);
            }
            match step {
                // Started: GL is up and the main window is open; add the injectable pane.
                0 if app_gl().is_some() && !gtk4::Window::list_toplevels().is_empty() => {
                    let (presenter, font) = clear_presenter((0, 0), 1.0);
                    let surface = crate::pane_surface::PaneSurface::new(Box::new(presenter));
                    let shared = Rc::clone(&snap);
                    surface.set_frame_func(move |surface, presenter: &mut dyn Presenter| {
                        let g = surface.geometry();
                        let p = params(g.size_px, g.scale, g.top_inset_px, red, font);
                        presenter.frame(&shared.borrow(), &p);
                    });
                    surface.set_size_request(160, 80);
                    let window = gtk4::Window::new();
                    window.set_child(Some(&surface));
                    window.present();
                    pane = Some((window, surface));
                    step = 1;
                }
                // Drawn once: the next frame meets the first loss, which recreates.
                1 if pane
                    .as_ref()
                    .is_some_and(|(_, s)| s.with_presenter(|p| p.counters().renders) >= 1) =>
                {
                    fail_next_render(lost());
                    *snap.borrow_mut() = keyed(1);
                    if let Some((_, surface)) = &pane {
                        surface.queue_draw();
                    }
                    step = 2;
                }
                // Recreated: the next frame meets the second loss within 10 s.
                2 if app_gl().is_some_and(|gl| gl.generation() == 1) => {
                    fail_next_render(lost());
                    *snap.borrow_mut() = keyed(2);
                    if let Some((_, surface)) = &pane {
                        surface.queue_draw();
                    }
                    step = 3;
                }
                3 => {
                    if let Some(alert) = gtk4::Window::list_toplevels().iter().find_map(find_alert)
                    {
                        println!("alert: {}", alert.body());
                        alert.close();
                        return glib::ControlFlow::Break;
                    }
                }
                _ => {}
            }
            glib::ControlFlow::Continue
        });
        let code = app.run_with_args(&["tililix"]);
        std::process::exit(i32::from(crate::exit_status(&app, code)));
    }

    /// A linked chain is forgotten (not deleted) by a context loss and links again on the
    /// fresh context from its kept sources.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh shader_library_recompiles"]
    fn shader_library_recompiles_after_a_context_loss() {
        use crate::presenter::test_support::{corpus_source, pump_until};
        use tililix_render::shader::library::ShaderStatus;

        crate::test_display::init_test_display();
        let display = gdk4::Display::default().expect("the wrapper's display");
        init(&display).expect("GL on the wrapper's display");
        let app = app_gl().expect("stored");
        let source = corpus_source("uniform_probe.glsl");
        app.make_current();
        let shader = app.shaders().request(&app.gl(), &source);
        let linked = |app: &AppGl| {
            app.make_current();
            let gl = app.gl();
            let mut library = app.shaders();
            library.poll(&gl);
            library.program(shader).is_some()
        };
        assert!(
            pump_until(Duration::from_secs(10), || linked(&app)),
            "the probe links"
        );

        assert_eq!(app.note_context_loss(), LossAction::Recreated);
        assert!(
            app.shaders().program(shader).is_none(),
            "no program of the lost context is handed out"
        );
        assert_eq!(app.shaders().status(shader), ShaderStatus::Compiling);
        assert!(
            pump_until(Duration::from_secs(10), || linked(&app)),
            "recompiled on the fresh context"
        );
        app.make_current();
        app.shaders().release(&app.gl(), shader);
    }

    /// The first `AlertDialog` at or below `widget`.
    fn find_alert(widget: &gtk4::Widget) -> Option<libadwaita::AlertDialog> {
        if let Some(alert) = widget.downcast_ref::<libadwaita::AlertDialog>() {
            return Some(alert.clone());
        }
        let mut child = widget.first_child();
        while let Some(current) = child {
            if let Some(alert) = find_alert(&current) {
                return Some(alert);
            }
            child = current.next_sibling();
        }
        None
    }
}
