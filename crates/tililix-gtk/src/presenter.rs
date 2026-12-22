//! The `Presenter` seam between a `PaneSurface` and the GL renderer.
//!
//! [`InlinePresenter`] renders synchronously on the main thread, inside the
//! widget's `snapshot()`; a render-thread presenter can replace it without
//! touching the widget. Inputs are plain `Send` data (`Snapshot`,
//! `FrameParams`); the output is a GDK texture wrapping a pooled GL texture
//! and its fence, returned to the pool only through GDK's release callback.

use std::cell::{Cell, RefCell, RefMut};
use std::marker::PhantomData;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use glib::prelude::*;
use tililix_render::clock::thread_cpu_time;
use tililix_render::compat::Snapshot;
use tililix_render::font::registry::GridHandle;
use tililix_render::font::system::FontSystem;
use tililix_render::frame::{FrameRenderer, Renderer, SHADER_FAILURE_LIMIT};
use tililix_render::gl::targets::PresentTexture;
use tililix_render::gl::{Gl, ResetStatus};
use tililix_render::types::{
    CauseSet, CellMetrics, FeatureSetId, FeatureSetting, FenceHandle, FontSpec, FrameKey,
    FrameParams, FrameStats, GlError, PaneMemory, PresentMode, RenderError, RenderedFrame,
    StackStep, TargetId,
};

use crate::gl_context::{AppGl, GlUnavailable, LossAction};

/// One texture GDK released: the GL generation it was drawn in, the texture, its fence.
type Release = (u64, TargetId, FenceHandle);

/// Schedules a redraw of the presenter's widget on the main loop. Called from any thread; it
/// makes no GL call and never draws by itself.
pub(crate) type Waker = Arc<dyn Fn() + Send + Sync>;

/// What GDK hands back, from any thread, and whom to tell about it.
#[derive(Default)]
struct Returns {
    /// Releases waiting for the owner thread.
    queue: Mutex<Vec<Release>>,
    /// A frame was skipped for want of a texture: the next release wakes the owner.
    starved: AtomicBool,
    /// The presenter is gone: every release schedules the orphan sweep.
    orphaned: AtomicBool,
    waker: Mutex<Option<Waker>>,
}

impl Returns {
    /// GDK's release, on any thread: queues it, then defers the orphan sweep or the owner's
    /// wake to the main loop. No GL call.
    fn release(&self, release: Release) {
        lock(self).push(release);
        if self.orphaned.load(Ordering::SeqCst) {
            glib::idle_add_once(sweep_orphans);
        } else if self.starved.swap(false, Ordering::SeqCst) {
            self.wake();
        }
    }

    /// Runs the owner's waker, if it set one.
    fn wake(&self) {
        let waker = self
            .waker
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        if let Some(waker) = waker {
            waker();
        }
    }
}

/// Releases shared between a presenter, its GDK textures and, once it is gone, its orphan.
type ReleaseQueue = Arc<Returns>;

/// Textures a dropped presenter still lent to GDK; deleted with their fence on release.
struct Orphan {
    generation: u64,
    queue: ReleaseQueue,
    textures: Vec<PresentTexture>,
}

thread_local! {
    /// Orphans of dropped presenters, deleted by whichever presenter touches GL next.
    static ORPHANS: RefCell<Vec<Orphan>> = const { RefCell::new(Vec::new()) };
}

/// Deletes orphaned textures GDK released, with their fences; orphans and releases of an
/// older GL generation are forgotten without a GL call. Context current.
fn drain_orphans(gl: &Gl, generation: u64) {
    ORPHANS.with(|orphans| {
        let mut orphans = orphans.borrow_mut();
        for orphan in orphans.iter_mut() {
            let released = std::mem::take(&mut *lock(&orphan.queue));
            if orphan.generation != generation {
                orphan.textures.clear();
                continue;
            }
            for (generation, target, fence) in released {
                if generation != orphan.generation {
                    // Drawn before a loss the renderer already saw: its fence died with it.
                    continue;
                }
                gl.delete_fence(fence);
                if let Some(index) = orphan.textures.iter().position(|t| t.id() == target) {
                    orphan.textures.swap_remove(index).delete(gl);
                }
            }
        }
        orphans.retain(|orphan| !orphan.textures.is_empty());
    });
}

/// Deferred by a release after the owner was dropped: deletes released orphans even when no
/// presenter is left to touch GL. Main thread.
fn sweep_orphans() {
    if ORPHANS.with(|orphans| orphans.borrow().is_empty()) {
        return;
    }
    let Some(app) = crate::gl_context::app_gl() else {
        return;
    };
    if app.is_fatal() {
        // The context is dead: forget the orphans without a GL call.
        ORPHANS.with(|orphans| orphans.borrow_mut().clear());
        return;
    }
    app.make_current();
    drain_orphans(&app.gl(), app.generation());
}

/// Orphaned textures still waiting for GDK.
#[cfg(test)]
fn orphan_textures() -> usize {
    ORPHANS.with(|orphans| orphans.borrow().iter().map(|o| o.textures.len()).sum())
}

/// `Direct` only under GTK's GPU-based GL renderer, which samples a GdkGLTexture through GL in
/// a context sharing ours (`gskglframe.c`) and honours its colour state: `GskNglRenderer`
/// (GPU-based since 4.14), and `GskGLRenderer` from GTK 4.18, when it replaced the old GL
/// renderer that samples the texture id as sRGB whatever its colour state. `FinalPass` under
/// any other renderer, or before the surface has one: Vulkan imports an RGBA8 GdkGLTexture as
/// a dmabuf without colour conversion (so a `Direct` srgb-linear texture would be sampled as
/// raw bytes) and downloads only when the export fails (`SRGB8_ALPHA8`, or no
/// `EGL_MESA_image_dma_buf_export`); Cairo downloads. `gtk` is the runtime (major, minor).
pub(crate) fn present_mode_for(renderer_type: Option<&str>, gtk: (u32, u32)) -> PresentMode {
    match renderer_type {
        Some("GskNglRenderer") => PresentMode::Direct,
        Some("GskGLRenderer") if gtk >= (4, 18) => PresentMode::Direct,
        _ => PresentMode::FinalPass,
    }
}

thread_local! {
    /// The last (GSK renderer, present mode) pair `log_present_choice` reported.
    static PRESENT_CHOICE: Cell<Option<(&'static str, PresentMode)>> = const { Cell::new(None) };
}

/// Logs at info, once per change per process, which GSK renderer shows the panes and the
/// present mode chosen for it; a surface without a renderer yet logs nothing. Main thread.
pub(crate) fn log_present_choice(renderer_type: Option<&'static str>, mode: PresentMode) {
    let Some(name) = renderer_type else {
        return;
    };
    if PRESENT_CHOICE.replace(Some((name, mode))) != Some((name, mode)) {
        let (major, minor) = runtime_gtk();
        log::info!(
            "GSK renderer {name} on GTK {major}.{minor}: pane frames present through {mode:?}"
        );
    }
}

/// The GTK the process runs on, as `present_mode_for` takes it.
pub(crate) fn runtime_gtk() -> (u32, u32) {
    (gtk4::major_version(), gtk4::minor_version())
}

/// Failures are logged at most this often per pane.
const FAILURE_LOG_INTERVAL: Duration = Duration::from_secs(1);

/// Whether `err` is the renderer stopping a shader or the whole stack, which skips them in the
/// pane (not a lost context, a pool miss or another GL error).
fn is_chain_failure(err: &RenderError) -> bool {
    matches!(
        err,
        RenderError::Gl(GlError::ShaderFailed { .. } | GlError::StackFailed(_))
    )
}

/// Produces pane textures for one `PaneSurface`. `InlinePresenter` renders synchronously on
/// the main thread; a render-thread presenter can replace it behind the same widget.
pub(crate) trait Presenter {
    /// Font, features, ligatures or scale changed: acquires the registry entry and interns
    /// the features. Takes effect at the next frame.
    fn set_font(
        &mut self,
        spec: &FontSpec,
        features: &[FeatureSetting],
        ligatures: bool,
    ) -> Result<FontState, RenderError>;
    /// The cell metrics `spec` would give, without making it the pane's font.
    /// Refuses what `set_font` refuses. The registry entry stays warm, so the
    /// `set_font` that follows costs nothing; the registry keeps at most one idle entry, so
    /// repeated probes cannot grow it.
    fn probe_metrics(&mut self, spec: &FontSpec) -> Result<CellMetrics, RenderError>;
    /// Device size and fractional scale; takes effect at the next frame.
    fn resize(&mut self, size_px: (u32, u32), scale: f64);
    /// Hidden panes keep only the last presented texture; the next visible frame rebuilds all.
    fn set_visible(&mut self, visible: bool);
    /// How frames reach GDK, from the GSK renderer showing them (`present_mode_for`); a change
    /// renders the next frame even if its key did not change.
    fn set_present_mode(&mut self, mode: PresentMode);
    /// Renders iff visible and the `FrameKey` changed (or the GL generation changed).
    /// Failures are logged at most once per second per pane; the last texture stays. Nothing
    /// renders after a fatal context loss. A frame whose params carry a shader goes through the
    /// chain's passes while the chain is linked; a renderer giving up on the chain fails its
    /// keys, and a failed shaded frame short of that asks for one more frame through the waker.
    fn frame(&mut self, snapshot: &Snapshot, params: &FrameParams);
    /// The causes of the cell births in the frames rendered since the last call, those GDK
    /// could not wrap included. Empty when nothing was born or no shader of the pane reads
    /// ages.
    fn take_births(&mut self) -> CauseSet;
    /// The newest finished texture, if any.
    fn latest(&self) -> Option<gdk4::Texture>;
    /// `waker` runs, from any thread, once a texture returns after a skipped frame, so the
    /// skipped output is drawn without any other trigger.
    fn set_waker(&mut self, waker: Waker);
    /// Device px; None before the first `set_font`.
    fn metrics(&self) -> Option<CellMetrics>;
    /// Fonts were installed or removed. A presenter with its own font system rebuilds it and
    /// deletes its grids' atlases, then draws nothing until the next `set_font`; one drawing
    /// with the app's does nothing (the app reloads that system and re-applies pane fonts).
    fn fontconfig_changed(&mut self);
    /// Totals since creation; `last_*` and `memory` describe the newest frame or hide.
    #[cfg_attr(
        not(any(test, feature = "bench")),
        allow(dead_code, reason = "read by display tests and the bench sink")
    )]
    fn counters(&self) -> PresenterCounters;
    /// Entries of the presenter's own font system; None when it draws with the app's.
    #[cfg(test)]
    fn font_entries(&self) -> Option<usize>;
    /// The grid this presenter draws with, for tests that follow its atlases.
    #[cfg(test)]
    fn grid_id(&self) -> Option<tililix_render::types::GridId>;
}

/// What `set_font` resolved: the grid's metrics and the feature set `FrameParams` must carry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct FontState {
    pub(crate) metrics: CellMetrics,
    pub(crate) feature_set: FeatureSetId,
}

/// Frame accounting of one presenter: built, reused, skipped (every pool texture lent to GDK)
/// and failed frames, plus the newest frame's stats and thread CPU.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[cfg_attr(
    not(any(test, feature = "bench")),
    allow(dead_code, reason = "read by display tests and the bench sink")
)]
pub(crate) struct PresenterCounters {
    pub(crate) renders: u64,
    pub(crate) reused: u64,
    pub(crate) skipped: u64,
    pub(crate) failures: u64,
    /// Frames rendered through a shader chain (a subset of `renders`).
    pub(crate) shader_renders: u64,
    pub(crate) last_stats: FrameStats,
    pub(crate) last_cpu_ns: u64,
    pub(crate) memory: PaneMemory,
}

/// At most one `true` per `FAILURE_LOG_INTERVAL`; the first call is always allowed.
#[derive(Debug, Default)]
struct RateLimit {
    last: Option<Instant>,
}

impl RateLimit {
    /// Whether a failure seen at `now` may be logged.
    fn allow(&mut self, now: Instant) -> bool {
        match self.last {
            Some(last) if now.duration_since(last) < FAILURE_LOG_INTERVAL => false,
            _ => {
                self.last = Some(now);
                true
            }
        }
    }
}

/// The queue's contents; a panic elsewhere never loses a release.
fn lock(returns: &Returns) -> MutexGuard<'_, Vec<Release>> {
    returns.queue.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Which `FontSystem` a presenter draws with: the app's (every pane) or one of its own (the
/// font picker's preview, so browsing families never grows the app's font table or evicts a
/// pane's warm entry).
enum PresenterFonts {
    App,
    /// Boxed: a pane's presenter (the common case) stays small.
    Own(Box<RefCell<FontSystem>>),
}

impl PresenterFonts {
    /// The system to draw with; release the borrow before anything that renders.
    fn get<'a>(&'a self, app: &'a AppGl) -> RefMut<'a, FontSystem> {
        match self {
            Self::App => app.fonts(),
            Self::Own(fonts) => fonts.borrow_mut(),
        }
    }
}

/// Renders synchronously on the main thread with the app-wide context. Owner thread only;
/// every GL call follows `AppGl::make_current`.
pub(crate) struct InlinePresenter<R: FrameRenderer = Renderer> {
    app: Rc<AppGl>,
    /// `App` for panes; `Own` only through `with_own_fonts`.
    fonts: PresenterFonts,
    renderer: R,
    grid: Option<GridHandle>,
    metrics: Option<CellMetrics>,
    size_px: (u32, u32),
    visible: bool,
    /// None until the surface first says which GSK renderer shows it.
    mode: Option<PresentMode>,
    generation: u64,
    last_key: Option<FrameKey>,
    releases: ReleaseQueue,
    latest: Option<gdk4::Texture>,
    latest_target: Option<TargetId>,
    counters: PresenterCounters,
    failure_log: RateLimit,
    /// The previous frame was redrawn because its atlas overflowed twice; one retry is enough,
    /// since a frame whose glyphs overflow an emptied atlas cannot draw them anyway.
    overflow_retry: bool,
    /// Shaded frames that failed in a row short of failing their chain, each followed by one
    /// more frame asked for; capped below `SHADER_FAILURE_LIMIT`, so a still pane cannot loop.
    shader_retries: u32,
    /// The causes stamped by the frames rendered since the last `take_births`.
    births: CauseSet,
    _not_send: PhantomData<*const ()>,
}

impl InlinePresenter<Renderer> {
    /// A presenter drawing with the GL frame renderer.
    pub(crate) fn new(app: Rc<AppGl>) -> Self {
        Self::with_renderer(app, Renderer::new())
    }

    /// A presenter drawing with a `FontSystem` of its own (the font picker's preview): the
    /// families it loads never enter the app's font table. Building it loads a font
    /// configuration (tens of ms); dropping it deletes its atlases from the app `Gl`.
    pub(crate) fn with_own_fonts(app: Rc<AppGl>) -> Self {
        let mut fonts = FontSystem::new();
        fonts.set_max_texture_size(app.gl().caps().max_texture_size);
        let mut presenter = Self::with_renderer(app, Renderer::new());
        presenter.fonts = PresenterFonts::Own(Box::new(RefCell::new(fonts)));
        presenter
    }
}

impl<R: FrameRenderer> InlinePresenter<R> {
    /// A visible presenter drawing with `renderer`; it renders nothing until `set_font`.
    pub(crate) fn with_renderer(app: Rc<AppGl>, renderer: R) -> Self {
        let generation = app.generation();
        Self {
            app,
            fonts: PresenterFonts::App,
            renderer,
            grid: None,
            metrics: None,
            size_px: (0, 0),
            visible: true,
            mode: None,
            generation,
            last_key: None,
            releases: ReleaseQueue::default(),
            latest: None,
            latest_target: None,
            counters: PresenterCounters::default(),
            failure_log: RateLimit::default(),
            overflow_retry: false,
            shader_retries: 0,
            births: CauseSet::default(),
            _not_send: PhantomData,
        }
    }

    /// The font system this presenter draws with (see `PresenterFonts`).
    fn fonts(&self) -> RefMut<'_, FontSystem> {
        self.fonts.get(&self.app)
    }

    /// Own fonts: drops every entry of the private system and deletes their atlases from the
    /// app `Gl`, without reloading its fonts; the context must be current and alive. App
    /// fonts: nothing.
    fn release_own_fonts(&self, gl: &Gl) {
        let PresenterFonts::Own(fonts) = &self.fonts else {
            return;
        };
        for grid in fonts.borrow_mut().release_all() {
            gl.drop_atlas(grid);
            #[cfg(test)]
            test_support::note_released_atlas(grid);
        }
    }

    /// Wraps a finished frame for GSK; GDK's release hands generation, target and fence back
    /// through the queue, never with a GL call of its own. A size GDK cannot describe keeps
    /// the last texture.
    fn present(&mut self, frame: RenderedFrame, cpu: Duration) {
        let RenderedFrame {
            texture,
            size_px,
            fence,
            stats,
            mode,
            births,
        } = frame;
        // Its cells are stamped whether or not GDK can show it: the births are owed either way.
        self.births = self.births.union(births);
        let sync = fence.raw();
        let generation = self.generation;
        let returns = Arc::clone(&self.releases);
        let release = move || returns.release((generation, texture, fence));
        let Some(built) = crate::ffi::build_gl_texture(
            &self.app.context(),
            texture,
            size_px,
            mode,
            sync,
            release,
        ) else {
            // Already handed back through the release queue; the last texture stays.
            log::warn!("pane texture of {size_px:?} px is too large for GDK, keeping the last one");
            return;
        };
        self.latest = Some(built);
        self.latest_target = Some(texture);
        self.counters.renders += 1;
        if stats.shader_passes > 0 {
            self.counters.shader_renders += 1;
        }
        self.counters.last_stats = stats;
        self.counters.last_cpu_ns = u64::try_from(cpu.as_nanos()).unwrap_or(u64::MAX);
    }

    /// Hands the textures GDK released back to the renderer, those drawn on a lost context
    /// included: the renderer forgot them at `context_lost` and drops each without a GL call
    /// when it comes back. Context current.
    fn reclaim_released(&mut self, gl: &Gl) {
        let released = std::mem::take(&mut *lock(&self.releases));
        for (_, target, fence) in released {
            self.renderer.reclaim(gl, target, fence);
        }
        drain_orphans(gl, self.generation);
    }

    /// After a context recreation (seen here or by another pane): forgets the renderer's GL
    /// handles without a GL call and forces a render. An own font system takes the new
    /// context's texture limit (the app's loss path only updates the app's system).
    fn follow_generation(&mut self) {
        let current = self.app.generation();
        if current == self.generation {
            return;
        }
        self.generation = current;
        self.renderer.context_lost();
        self.last_key = None;
        if let PresenterFonts::Own(fonts) = &self.fonts {
            fonts
                .borrow_mut()
                .set_max_texture_size(self.app.gl().caps().max_texture_size);
        }
    }

    /// A failed frame keeps the last texture. A lost context is rebuilt once on a fresh one;
    /// anything else is logged at most once per second.
    fn on_failure(&mut self, gl: &Gl, err: &RenderError) {
        let lost = matches!(err, RenderError::Gl(GlError::ContextLost))
            || gl.reset_status() == ResetStatus::Lost;
        if lost {
            self.on_context_lost();
            return;
        }
        if self.failure_log.allow(Instant::now()) {
            log::warn!("pane frame failed, keeping the last one: {err}");
        }
    }

    /// After a failed shaded frame that did not fail its chain (nor lose the context), asks
    /// for one more frame from an idle: a still pane draws nothing else, so it would keep its
    /// old frame and never reach the chain's failure limit. Below that limit only.
    fn retry_shaded(&mut self, shaded: bool, err: &RenderError) {
        let final_or_lost = is_chain_failure(err)
            || matches!(err, RenderError::Gl(GlError::ContextLost))
            || self.app.is_fatal();
        if !shaded || final_or_lost {
            self.shader_retries = 0;
            return;
        }
        if self.shader_retries + 1 >= SHADER_FAILURE_LIMIT {
            return;
        }
        self.shader_retries += 1;
        self.releases.wake();
    }

    /// Rebuilds on a fresh app-wide context, or forgets every GL handle and shows the alert on
    /// a second loss within 10 s.
    fn on_context_lost(&mut self) {
        if self.app.note_context_loss() == LossAction::Recreated {
            self.follow_generation();
            return;
        }
        self.renderer.context_lost();
        self.last_key = None;
        // `note_context_loss` latched and logged the fatal loss; this shows the alert.
        let app = gio::Application::default().and_downcast::<crate::application::Application>();
        if let Some(app) = app {
            crate::gl_context::show_unavailable(&app, &GlUnavailable::Load(GlError::ContextLost));
        }
    }

    /// The renderer, for tests that make it fail.
    #[cfg(test)]
    pub(crate) fn renderer_mut(&mut self) -> &mut R {
        &mut self.renderer
    }
}

impl<R: FrameRenderer> Presenter for InlinePresenter<R> {
    fn set_font(
        &mut self,
        spec: &FontSpec,
        features: &[FeatureSetting],
        ligatures: bool,
    ) -> Result<FontState, RenderError> {
        #[cfg(test)]
        if test_support::refused(&spec.family) {
            return Err(tililix_render::types::FontError::NoFont(spec.family.clone()).into());
        }
        let (grid, metrics, feature_set) = {
            let mut fonts = self.fonts();
            let grid = fonts.acquire(spec)?;
            let metrics = fonts.metrics(&grid);
            let feature_set = fonts.intern_features(&grid, features, ligatures);
            (grid, metrics, feature_set)
        };
        self.grid = Some(grid);
        self.metrics = Some(metrics);
        self.last_key = None;
        Ok(FontState {
            metrics,
            feature_set,
        })
    }

    fn probe_metrics(&mut self, spec: &FontSpec) -> Result<CellMetrics, RenderError> {
        #[cfg(test)]
        if test_support::refused(&spec.family) {
            return Err(tililix_render::types::FontError::NoFont(spec.family.clone()).into());
        }
        let mut fonts = self.fonts();
        let grid = fonts.acquire(spec)?;
        Ok(fonts.metrics(&grid))
    }

    fn set_waker(&mut self, waker: Waker) {
        *self
            .releases
            .waker
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(waker);
    }

    fn resize(&mut self, size_px: (u32, u32), _scale: f64) {
        self.size_px = size_px;
    }

    fn set_present_mode(&mut self, mode: PresentMode) {
        if self.mode == Some(mode) {
            return;
        }
        log::debug!("pane presents through {mode:?}");
        self.mode = Some(mode);
        self.renderer.set_present_mode(mode);
        self.last_key = None;
    }

    fn set_visible(&mut self, visible: bool) {
        if visible == self.visible {
            return;
        }
        self.visible = visible;
        if visible {
            // The renderer rebuilds every row after `hide`; the key alone would skip it.
            self.last_key = None;
            return;
        }
        if self.app.is_fatal() {
            return;
        }
        self.follow_generation();
        self.app.make_current();
        let gl = self.app.gl();
        self.reclaim_released(&gl);
        self.renderer.hide(&gl, self.latest_target);
        self.counters.memory = self.renderer.memory();
    }

    fn frame(&mut self, snapshot: &Snapshot, params: &FrameParams) {
        // A fatal loss: the alert is up and the context is dead; the last texture stays.
        if self.app.is_fatal() || !self.visible || self.size_px.0 == 0 || self.size_px.1 == 0 {
            return;
        }
        self.follow_generation();
        let (Some(grid), Some(metrics)) = (self.grid.clone(), self.metrics) else {
            return;
        };
        let epoch = self.fonts().epoch(&grid);
        let key = FrameKey::new(snapshot, params, epoch, grid.id(), metrics);
        if self.latest.is_some() && self.last_key == Some(key) {
            self.counters.reused += 1;
            return;
        }
        self.app.make_current();
        let gl = self.app.gl();
        self.reclaim_released(&gl);
        // The stack's programs, copied out of the library before rendering; none (the plain
        // path) without a shader or while any of its shaders is not linked on this context.
        let steps: Vec<StackStep> = params
            .shader
            .as_ref()
            .and_then(|shader| {
                let library = self.app.shaders();
                shader
                    .stack
                    .iter()
                    .map(|entry| {
                        library.program(entry.shader).map(|program| StackStep {
                            slot: entry.slot,
                            program,
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();
        if !steps.is_empty() {
            // Before the frame: a shader that never returns may lose the context on its very
            // first frame, and the alert of a fatal loss must name custom shaders then too.
            crate::gl_context::note_shaders_ran();
        }
        let start = thread_cpu_time();
        let result = self.renderer.render_shaded(
            &gl,
            &mut self.fonts.get(&self.app),
            &grid,
            snapshot,
            params,
            &steps,
        );
        let cpu = thread_cpu_time().saturating_sub(start);
        let dropped = self.fonts().take_dropped();
        for grid in dropped {
            gl.drop_atlas(grid);
        }
        match result {
            Ok(frame) => {
                self.shader_retries = 0;
                self.releases.starved.store(false, Ordering::SeqCst);
                self.present(frame, cpu);
                let (epoch, reset_pending) = {
                    let fonts = self.fonts();
                    (fonts.epoch(&grid), fonts.reset_pending(&grid))
                };
                if reset_pending && !self.overflow_retry {
                    // Glyphs were skipped: the next frame starts on an emptied atlas and can
                    // draw them, so ask for it even if nothing else changes.
                    self.overflow_retry = true;
                    self.last_key = None;
                    self.releases.wake();
                } else {
                    self.overflow_retry = false;
                    // The epoch after the render: an atlas reset inside it belongs to this frame.
                    self.last_key =
                        Some(FrameKey::new(snapshot, params, epoch, grid.id(), metrics));
                }
            }
            Err(RenderError::PoolExhausted) => {
                self.counters.skipped += 1;
                self.releases.starved.store(true, Ordering::SeqCst);
                // A release that landed after the reclaim above found nobody starved.
                if !lock(&self.releases).is_empty()
                    && self.releases.starved.swap(false, Ordering::SeqCst)
                {
                    self.releases.wake();
                }
            }
            Err(err) => {
                self.counters.failures += 1;
                match &err {
                    RenderError::Gl(GlError::ShaderFailed { slot, message }) => {
                        crate::shaders::registry().slot_failed_in_frame(*slot, message.clone());
                    }
                    RenderError::Gl(GlError::StackFailed(message)) => {
                        let slots = params
                            .shader
                            .as_ref()
                            .map(|frame| frame.stack.iter().map(|entry| entry.slot).collect())
                            .unwrap_or_default();
                        crate::shaders::registry().stack_failed_in_frame(slots, message.clone());
                    }
                    _ => {}
                }
                let shaded = params.shader.is_some() && !steps.is_empty();
                self.on_failure(&gl, &err);
                self.retry_shaded(shaded, &err);
            }
        }
        self.counters.memory = self.renderer.memory();
    }

    fn take_births(&mut self) -> CauseSet {
        std::mem::take(&mut self.births)
    }

    fn latest(&self) -> Option<gdk4::Texture> {
        self.latest.clone()
    }

    fn metrics(&self) -> Option<CellMetrics> {
        self.metrics
    }

    fn fontconfig_changed(&mut self) {
        let PresenterFonts::Own(fonts) = &self.fonts else {
            return;
        };
        fonts.borrow_mut().fontconfig_changed();
        if !self.app.is_fatal() {
            // A dead context took its atlases with it; a live one deletes them now.
            self.app.make_current();
            let gl = self.app.gl();
            self.release_own_fonts(&gl);
        }
        self.grid = None;
        self.metrics = None;
        self.last_key = None;
    }

    fn counters(&self) -> PresenterCounters {
        self.counters
    }

    #[cfg(test)]
    fn font_entries(&self) -> Option<usize> {
        match &self.fonts {
            PresenterFonts::App => None,
            PresenterFonts::Own(fonts) => Some(fonts.borrow().entry_count()),
        }
    }

    #[cfg(test)]
    fn grid_id(&self) -> Option<tililix_render::types::GridId> {
        self.grid.as_ref().map(GridHandle::id)
    }
}

impl<R: FrameRenderer> Drop for InlinePresenter<R> {
    /// The owner's explicit release: GL objects of a lost or dead context are abandoned, the
    /// rest are deleted with the owning context current, the atlases of an own font system
    /// included.
    fn drop(&mut self) {
        // Our reference goes first, so a texture nobody else holds is released right here.
        self.latest = None;
        if self.app.is_fatal() {
            // The context is dead: abandon its objects without a GL call.
            self.renderer.context_lost();
            return;
        }
        // From here on, a release schedules the orphan sweep itself.
        self.releases.orphaned.store(true, Ordering::SeqCst);
        self.follow_generation();
        self.app.make_current();
        let gl = self.app.gl();
        self.reclaim_released(&gl);
        let lent = self.renderer.destroy(&gl);
        self.release_own_fonts(&gl);
        if !lent.is_empty() {
            let orphan = Orphan {
                generation: self.generation,
                queue: Arc::clone(&self.releases),
                textures: lent,
            };
            ORPHANS.with(|orphans| orphans.borrow_mut().push(orphan));
        }
    }
}

#[cfg(test)]
pub(crate) mod test_support {
    //! A clear-colour `FrameRenderer` and the fixtures shared by presenter and widget tests.

    use std::rc::Rc;
    use std::time::{Duration, Instant};

    use tililix_render::compat::Snapshot;
    use tililix_render::font::registry::GridHandle;
    use tililix_render::font::system::FontSystem;
    use tililix_render::frame::FrameRenderer;
    use tililix_render::gl::paint::{FrameUniforms, Painter};
    use tililix_render::gl::targets::{PresentTexture, SceneTarget};
    use tililix_render::gl::Gl;
    use tililix_render::types::{
        CauseSet, CursorStyle, FenceHandle, FontRenderOptions, FontSpec, FrameParams, FrameStats,
        GridId, PaneMemory, PresentMode, RenderError, RenderedFrame, SearchColors, SrgbAlpha,
        TargetId, UnfocusedEffects,
    };

    use super::{FontState, InlinePresenter, Presenter};
    use crate::gl_context::AppGl;

    /// Most presentation textures one pane holds, free and lent to GDK together.
    pub(crate) const POOL_CAP: usize = 3;

    /// Opaque red, the colour most tests clear to.
    pub(crate) const RED: SrgbAlpha = SrgbAlpha {
        rgb: [255, 0, 0],
        alpha: 1.0,
    };

    thread_local! {
        /// The next `ClearRenderer::render` on this thread, whichever pane it draws, returns this.
        static FAIL_NEXT_RENDER: std::cell::RefCell<Option<RenderError>> =
            const { std::cell::RefCell::new(None) };
    }

    thread_local! {
        /// `InlinePresenter::set_font` refuses this family on this thread.
        static REFUSED_FAMILY: std::cell::RefCell<Option<String>> =
            const { std::cell::RefCell::new(None) };
    }

    thread_local! {
        /// Grids whose atlases a presenter's own font system released on this thread.
        static RELEASED_ATLASES: std::cell::RefCell<Vec<GridId>> =
            const { std::cell::RefCell::new(Vec::new()) };
    }

    /// Records a grid `release_own_fonts` deleted the atlases of.
    pub(super) fn note_released_atlas(grid: GridId) {
        RELEASED_ATLASES.with(|released| released.borrow_mut().push(grid));
    }

    /// Grids whose atlases presenters with their own font system released, oldest first.
    pub(crate) fn released_atlases() -> Vec<GridId> {
        RELEASED_ATLASES.with(|released| released.borrow().clone())
    }

    /// Makes every presenter on this thread refuse `family` (None: refuse nothing), as a
    /// font that cannot be loaded or measured is.
    pub(crate) fn refuse_family(family: Option<&str>) {
        REFUSED_FAMILY.with(|slot| *slot.borrow_mut() = family.map(str::to_owned));
    }

    /// Whether `refuse_family` named `family`.
    pub(super) fn refused(family: &str) -> bool {
        REFUSED_FAMILY.with(|slot| slot.borrow().as_deref() == Some(family))
    }

    /// Makes the next render of any `ClearRenderer` fail with `err`: reaches a presenter that
    /// a `PaneSurface` owns, where `renderer_mut` cannot.
    pub(crate) fn fail_next_render(err: RenderError) {
        FAIL_NEXT_RENDER.with(|slot| *slot.borrow_mut() = Some(err));
    }

    /// Clears the whole texture to `params.background`, under the real renderer's pool rules:
    /// at most `POOL_CAP` textures, reuse only after GDK's release, stale sizes deleted then.
    #[derive(Default)]
    pub(crate) struct ClearRenderer {
        free: Vec<PresentTexture>,
        held: Vec<PresentTexture>,
        scene: Option<SceneTarget>,
        size_px: (u32, u32),
        hidden: bool,
        next_slot: u8,
        /// Encoding of the next frames, as `set_present_mode` left it.
        pub(crate) mode: PresentMode,
        /// The next `render` returns this instead of drawing.
        pub(crate) fail_next: Option<RenderError>,
        pub(crate) context_lost_calls: u32,
        /// Textures lent to GDK when the context was lost; their release makes no GL call.
        pub(crate) lost: Vec<TargetId>,
        /// Reported as every frame's births (the `take_births` tests).
        pub(crate) births: CauseSet,
        /// The next frame reports this size instead of its own: one GDK cannot describe.
        pub(crate) misreport_size: Option<(u32, u32)>,
    }

    impl ClearRenderer {
        /// Bytes of every texture this pane owns, the scene target included.
        fn bytes(&self) -> u64 {
            let pool: u64 = self
                .free
                .iter()
                .chain(&self.held)
                .map(PresentTexture::bytes)
                .sum();
            pool + self.scene.as_ref().map_or(0, SceneTarget::bytes)
        }

        /// Number of textures this pane owns, the scene target included.
        fn count(&self) -> u32 {
            let pool = u32::try_from(self.free.len() + self.held.len()).unwrap_or(u32::MAX);
            pool + u32::from(self.scene.is_some())
        }
    }

    impl FrameRenderer for ClearRenderer {
        fn render(
            &mut self,
            gl: &Gl,
            fonts: &mut FontSystem,
            grid: &GridHandle,
            _snapshot: &Snapshot,
            params: &FrameParams,
        ) -> Result<RenderedFrame, RenderError> {
            let injected = FAIL_NEXT_RENDER.with(|slot| slot.borrow_mut().take());
            if let Some(err) = self.fail_next.take().or(injected) {
                return Err(err);
            }
            let size = params.size_px;
            if size.0 == 0 || size.1 == 0 {
                return Err(RenderError::ZeroSize);
            }
            self.hidden = false;
            let mut stats = FrameStats {
                frames_built: 1,
                ..FrameStats::default()
            };
            if self.size_px != size {
                self.size_px = size;
                for stale in self.free.drain(..) {
                    stale.delete(gl);
                }
                if let Some(scene) = self.scene.take() {
                    scene.delete(gl);
                }
            }
            let mode = self.mode;
            self.free.retain(|t| t.mode() == mode);
            if mode == PresentMode::Direct {
                if let Some(scene) = self.scene.take() {
                    scene.delete(gl);
                }
            } else if self.scene.is_none() {
                let scene = SceneTarget::new(gl, size)?;
                stats.texture_allocations += 1;
                stats.texture_bytes_allocated += scene.bytes();
                self.scene = Some(scene);
            }
            let target = match self.free.pop() {
                Some(target) => target,
                None if self.held.len() >= POOL_CAP => return Err(RenderError::PoolExhausted),
                None => {
                    let target = PresentTexture::with_mode(gl, size, self.next_slot, mode)?;
                    self.next_slot = self.next_slot.wrapping_add(1);
                    stats.texture_allocations += 1;
                    stats.texture_bytes_allocated += target.bytes();
                    target
                }
            };
            let metrics = fonts.metrics(grid);
            let uniforms = FrameUniforms {
                viewport_px: size,
                grid_origin_px: (0, i32::try_from(params.top_inset_px).unwrap_or(i32::MAX)),
                cell_px: (metrics.width, metrics.height),
                grid: grid.id(),
            };
            let begun = match self.scene.as_ref() {
                Some(scene) => Painter::begin(gl, scene, &uniforms, params.background),
                None => Painter::begin_direct(gl, &target, &uniforms, params.background),
            };
            let painted = begun.and_then(|painter| painter.finish(&target));
            let (fence, paint) = match painted {
                Ok(done) => done,
                Err(e) => {
                    self.free.push(target);
                    return Err(e.into());
                }
            };
            stats.draw_calls = paint.draw_calls;
            let texture = target.id();
            self.held.push(target);
            stats.texture_bytes_resident = self.bytes();
            Ok(RenderedFrame {
                texture,
                size_px: self.misreport_size.take().unwrap_or(size),
                fence,
                stats,
                mode,
                births: self.births,
            })
        }

        fn reclaim(&mut self, gl: &Gl, target: TargetId, fence: FenceHandle) {
            if let Some(index) = self.lost.iter().position(|&id| id == target) {
                self.lost.swap_remove(index);
                return;
            }
            gl.delete_fence(fence);
            let Some(index) = self.held.iter().position(|t| t.id() == target) else {
                return;
            };
            let texture = self.held.swap_remove(index);
            if self.hidden || texture.size_px() != self.size_px {
                texture.delete(gl);
            } else {
                self.free.push(texture);
            }
        }

        fn hide(&mut self, gl: &Gl, _keep: Option<TargetId>) {
            self.hidden = true;
            for texture in self.free.drain(..) {
                texture.delete(gl);
            }
            if let Some(scene) = self.scene.take() {
                scene.delete(gl);
            }
        }

        fn context_lost(&mut self) {
            self.context_lost_calls += 1;
            self.free.clear();
            self.lost.extend(self.held.drain(..).map(|t| t.id()));
            self.scene = None;
            self.size_px = (0, 0);
        }

        fn destroy(&mut self, gl: &Gl) -> Vec<PresentTexture> {
            for texture in self.free.drain(..) {
                texture.delete(gl);
            }
            if let Some(scene) = self.scene.take() {
                scene.delete(gl);
            }
            std::mem::take(&mut self.held)
        }

        fn set_present_mode(&mut self, mode: PresentMode) {
            self.mode = mode;
        }

        fn memory(&self) -> PaneMemory {
            PaneMemory {
                textures: self.count(),
                texture_bytes: self.bytes(),
                ..PaneMemory::default()
            }
        }
    }

    /// The app GL context of the wrapper's display, created on first use.
    pub(crate) fn app_gl() -> Rc<AppGl> {
        let display = gdk4::Display::default().expect("the wrapper's display");
        crate::gl_context::init(&display).unwrap_or_else(|e| panic!("{}", e.user_message(false)));
        crate::gl_context::app_gl().expect("init stores the AppGl")
    }

    /// Any installed monospace face; `ClearRenderer` reads only its metrics.
    pub(crate) fn font_spec(scale: f64) -> FontSpec {
        FontSpec::new("Monospace", 11.0, 96.0, scale, FontRenderOptions::default())
    }

    /// A presenter on `ClearRenderer` with the test font set and resized to `size_px`.
    pub(crate) fn clear_presenter(
        size_px: (u32, u32),
        scale: f64,
    ) -> (InlinePresenter<ClearRenderer>, FontState) {
        let mut presenter = InlinePresenter::with_renderer(app_gl(), ClearRenderer::default());
        let font = presenter
            .set_font(&font_spec(scale), &[], true)
            .expect("the test font");
        presenter.resize(size_px, scale);
        (presenter, font)
    }

    /// Params of a focused pane with a visible block cursor, cleared to `background`.
    pub(crate) fn params(
        size_px: (u32, u32),
        scale: f64,
        top_inset_px: u32,
        background: SrgbAlpha,
        font: FontState,
    ) -> FrameParams {
        FrameParams {
            size_px,
            scale,
            top_inset_px,
            focused: true,
            cursor_visible: true,
            cursor_style: CursorStyle::Block,
            selection_color: SrgbAlpha {
                rgb: [53, 132, 228],
                alpha: 0.4,
            },
            hovered_url: Vec::new(),
            unfocused: UnfocusedEffects::default(),
            background,
            ligatures: true,
            feature_set: font.feature_set,
            preedit: None,
            search_colors: SearchColors::default(),
            shader: None,
        }
    }

    /// A 4×10 terminal's snapshot after `text`. Its generation is the same for every `text`
    /// (one fresh terminal, one copy), so two of these share a frame key; use `keyed` for
    /// frames that must differ.
    pub(crate) fn snapshot_of(text: &[u8]) -> Snapshot {
        let mut terminal =
            tililix_render::compat::testing::Term::new(4, 10, (8, 16), [255; 3], [0; 3]);
        terminal.feed(text);
        terminal.snapshot()
    }

    /// A snapshot whose frame key differs for every `n` below 40 (and from `snapshot_of`'s):
    /// the selection runs from cell (0, 0) to (n / 10, n % 10).
    pub(crate) fn keyed(n: usize) -> Snapshot {
        assert!(n < 40, "a 4×10 screen holds 40 distinct selection ends");
        let mut snapshot = snapshot_of(b"keyed");
        snapshot.set_selection(Some(((0, 0), (n / 10, n % 10))));
        snapshot
    }

    /// Runs the main loop until `done` holds or `limit` passes; returns whether it held.
    ///
    /// The deadline is checked between main-loop iterations only. An iteration that blocks
    /// (a draw waiting on a terminal lock another thread holds) is never interrupted, so
    /// `limit` does not bound it. A test that holds a pane's lock on another thread while
    /// pumping must use `hold_lock_elsewhere_for_test`, which lets go as soon as a draw
    /// blocks on it, and never a holder that waits for the pump to finish.
    pub(crate) fn pump_until(limit: Duration, mut done: impl FnMut() -> bool) -> bool {
        let ctx = glib::MainContext::default();
        let deadline = Instant::now() + limit;
        while Instant::now() < deadline {
            if done() {
                return true;
            }
            ctx.iteration(false);
            std::thread::sleep(Duration::from_millis(1));
        }
        done()
    }

    /// Runs the main loop for `span`; bounded as [`pump_until`] is.
    pub(crate) fn pump_for(span: Duration) {
        pump_until(span, || false);
    }

    /// Runs the main loop for `n` frame-clock ticks of `widget`'s window (10 s cap): a frame
    /// count rather than a duration, for waits that assert nothing happens meanwhile.
    pub(crate) fn pump_frames(widget: &impl gtk4::prelude::IsA<gtk4::Widget>, n: u32) {
        use gtk4::prelude::WidgetExtManual;
        let seen = std::rc::Rc::new(std::cell::Cell::new(0u32));
        let counter = std::rc::Rc::clone(&seen);
        let id = widget.add_tick_callback(move |_, _| {
            counter.set(counter.get() + 1);
            glib::ControlFlow::Continue
        });
        let done = pump_until(Duration::from_secs(10), || seen.get() >= n);
        id.remove();
        assert!(done, "only {} of {n} frame-clock ticks", seen.get());
    }

    /// Top-left pixel of `texture` as premultiplied RGBA8, read back through GDK.
    pub(crate) fn first_pixel(texture: &gdk4::Texture) -> [u8; 4] {
        let mut downloader = gdk4::TextureDownloader::new(texture);
        downloader.set_format(gdk4::MemoryFormat::R8g8b8a8Premultiplied);
        let (bytes, _stride) = downloader.download_bytes();
        [bytes[0], bytes[1], bytes[2], bytes[3]]
    }

    /// A file of the renderer's vendored shader corpus.
    pub(crate) fn corpus_path(name: &str) -> std::path::PathBuf {
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../tililix-render/tests/shaders")
            .join(name)
    }

    /// A corpus file, validated as the loader would.
    pub(crate) fn corpus_source(
        name: &str,
    ) -> std::sync::Arc<tililix_render::shader::source::ShaderSource> {
        let path = corpus_path(name);
        let bytes = std::fs::read(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        std::sync::Arc::new(
            tililix_render::shader::source::validate(bytes).expect("a valid corpus file"),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tililix_render::shader::library::ShaderId;

    use super::test_support::*;
    use gdk4::prelude::*;
    use tililix_render::shader::inputs::PaneInputs;
    use tililix_render::types::{ShaderFrame, SlotId, SrgbAlpha, StackEntry};

    #[test]
    fn only_a_gpu_gl_renderer_gets_direct_frames() {
        for gtk in [(4, 16), (4, 17), (4, 18), (4, 22), (5, 0)] {
            assert_eq!(
                present_mode_for(Some("GskNglRenderer"), gtk),
                PresentMode::Direct,
                "{gtk:?}"
            );
        }
        for gtk in [(4, 16), (4, 17)] {
            assert_eq!(
                present_mode_for(Some("GskGLRenderer"), gtk),
                PresentMode::FinalPass,
                "{gtk:?}: the old GL renderer ignores the colour state"
            );
        }
        for gtk in [(4, 18), (4, 22), (5, 0)] {
            assert_eq!(
                present_mode_for(Some("GskGLRenderer"), gtk),
                PresentMode::Direct,
                "{gtk:?}"
            );
        }
        for other in [
            Some("GskVulkanRenderer"),
            Some("GskCairoRenderer"),
            Some("GskGLRendererSubclass"),
            None,
        ] {
            assert_eq!(
                present_mode_for(other, (4, 22)),
                PresentMode::FinalPass,
                "{other:?}"
            );
        }
    }

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh presenter_direct"]
    fn presenter_direct_frames_are_declared_linear_and_a_switch_renders() {
        crate::test_display::init_test_display();
        let size = (64, 32);
        let (mut presenter, font) = clear_presenter(size, 1.0);
        let snap = snapshot_of(b"hi");
        let opaque = params(size, 1.0, 0, RED, font);
        presenter.set_present_mode(PresentMode::Direct);
        presenter.frame(&snap, &opaque);
        let texture = presenter.latest().expect("a texture");
        assert!(texture.color_state() == gdk4::ColorState::srgb_linear());
        assert_eq!(presenter.counters().memory.textures, 1, "no scene target");

        presenter.set_present_mode(PresentMode::Direct);
        presenter.frame(&snap, &opaque);
        assert_eq!(
            presenter.counters().reused,
            1,
            "same mode, same key: reused"
        );

        presenter.set_present_mode(PresentMode::FinalPass);
        presenter.frame(&snap, &opaque);
        assert_eq!(presenter.counters().renders, 2, "a mode switch renders");
        let texture = presenter.latest().expect("a texture");
        assert!(texture.color_state() == gdk4::ColorState::srgb());
        assert_eq!(first_pixel(&texture), [255, 0, 0, 255]);
    }

    #[test]
    fn failures_are_logged_at_most_once_per_second() {
        let t0 = Instant::now();
        let mut limit = RateLimit::default();
        assert!(limit.allow(t0), "the first failure is logged");
        assert!(!limit.allow(t0 + Duration::from_millis(999)));
        assert!(limit.allow(t0 + Duration::from_secs(1)));
        assert!(!limit.allow(t0 + Duration::from_millis(1500)));
    }

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh presenter_renders"]
    fn presenter_renders_the_background_and_reuses_an_unchanged_key() {
        crate::test_display::init_test_display();
        let size = (64, 32);
        let bare = InlinePresenter::with_renderer(app_gl(), ClearRenderer::default());
        assert_eq!(bare.metrics(), None, "no font yet");
        let (mut presenter, font) = clear_presenter(size, 1.0);
        assert_eq!(presenter.metrics(), Some(font.metrics));
        assert!(presenter.latest().is_none());

        let snap = snapshot_of(b"hi");
        let opaque = params(size, 1.0, 0, RED, font);
        presenter.frame(&snap, &opaque);
        let texture = presenter.latest().expect("a texture");
        assert_eq!((texture.width(), texture.height()), (64, 32));
        assert_eq!(first_pixel(&texture), [255, 0, 0, 255]);
        let counters = presenter.counters();
        assert_eq!((counters.renders, counters.reused), (1, 0));
        assert_eq!(counters.last_stats.frames_built, 1);
        assert!(counters.last_cpu_ns > 0, "thread CPU of the render");

        presenter.frame(&snap, &opaque);
        let counters = presenter.counters();
        assert_eq!(
            (counters.renders, counters.reused),
            (1, 1),
            "same key, no render"
        );

        let translucent = params(
            size,
            1.0,
            0,
            SrgbAlpha {
                rgb: [255, 0, 0],
                alpha: 0.5,
            },
            font,
        );
        presenter.frame(&snap, &translucent);
        assert_eq!(presenter.counters().renders, 2, "a params change renders");
        let pixel = first_pixel(&presenter.latest().expect("a texture"));
        assert!(
            (126..=129).contains(&pixel[0]) && (126..=129).contains(&pixel[3]),
            "premultiplied half-transparent red, got {pixel:?}"
        );
    }

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh presenter_births"]
    fn presenter_births_are_the_union_since_the_last_take() {
        use tililix_render::types::{CauseSet, CellCause};
        crate::test_display::init_test_display();
        let size = (64, 32);
        let (mut presenter, font) = clear_presenter(size, 1.0);
        let opaque = params(size, 1.0, 0, RED, font);
        let one = |cause| {
            let mut set = CauseSet::default();
            set.insert(cause);
            set
        };
        assert_eq!(
            presenter.take_births(),
            CauseSet::default(),
            "nothing presented yet"
        );
        presenter.renderer_mut().births = one(CellCause::Written);
        presenter.frame(&keyed(1), &opaque);
        presenter.renderer_mut().births = one(CellCause::Typed);
        presenter.frame(&keyed(2), &opaque);
        let mut both = one(CellCause::Written);
        both.insert(CellCause::Typed);
        assert_eq!(presenter.take_births(), both);
        assert_eq!(presenter.take_births(), CauseSet::default(), "taken once");
        presenter.renderer_mut().births = one(CellCause::Pasted);
        presenter.frame(&keyed(2), &opaque);
        assert_eq!(
            presenter.take_births(),
            CauseSet::default(),
            "a reused frame presents nothing"
        );
        presenter.renderer_mut().births = one(CellCause::Swap);
        presenter.renderer_mut().misreport_size = Some((u32::MAX, 1));
        presenter.frame(&keyed(3), &opaque);
        assert_eq!(
            presenter.take_births(),
            one(CellCause::Swap),
            "a frame GDK cannot wrap still reports its births"
        );
    }

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh presenter_atlas_overflow"]
    fn presenter_atlas_overflow_asks_for_one_more_frame() {
        use tililix_render::types::{FontId, GlyphFlags, GlyphKey};
        crate::test_display::init_test_display();
        let size = (64, 32);
        let (mut presenter, font) = clear_presenter(size, 1.0);
        let wakes = Arc::new(std::sync::atomic::AtomicU32::new(0));
        let counted = Arc::clone(&wakes);
        presenter.set_waker(Arc::new(move || {
            counted.fetch_add(1, Ordering::SeqCst);
        }));
        let p = params(size, 1.0, 0, RED, font);
        let snap = snapshot_of(b"overflow");
        presenter.frame(&snap, &p);
        assert_eq!(presenter.counters().renders, 1);

        // Overflow the grid's atlas twice in one frame: the second overflow skips glyphs.
        {
            let app = app_gl();
            let mut fonts = app.fonts();
            fonts.set_max_texture_size(64);
            let grid = fonts.acquire(&font_spec(1.0)).expect("the test font");
            for codepoint in 0x2500..0x2600 {
                let key = GlyphKey {
                    font: FontId::SPRITE,
                    glyph: codepoint,
                    flags: GlyphFlags::empty(),
                    constraint: 0,
                };
                let _ = fonts.glyph(&grid, key);
                if fonts.reset_pending(&grid) {
                    break;
                }
            }
            assert!(
                fonts.reset_pending(&grid),
                "the atlas never overflowed twice"
            );
        }
        presenter.frame(&keyed(1), &p);
        assert_eq!(presenter.counters().renders, 2);
        assert_eq!(wakes.load(Ordering::SeqCst), 1, "no redraw was asked for");
        presenter.frame(&keyed(1), &p);
        assert_eq!(
            presenter.counters().renders,
            3,
            "the frame missing glyphs was not drawn again"
        );
        // This renderer never starts an atlas frame, so the reset stays pending: one retry only.
        presenter.frame(&keyed(1), &p);
        assert_eq!(presenter.counters().renders, 3, "the retry loops");
        assert_eq!(wakes.load(Ordering::SeqCst), 1);
    }

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh presenter_pool_full"]
    fn presenter_pool_full_skips_the_frame_until_gdk_releases() {
        crate::test_display::init_test_display();
        let size = (64, 32);
        let (mut presenter, font) = clear_presenter(size, 1.0);
        let p = params(size, 1.0, 0, RED, font);
        // Stand in for GSK: keep every texture alive, so none is released.
        let mut held = Vec::new();
        for n in 1..=3 {
            presenter.frame(&keyed(n), &p);
            assert_eq!(presenter.counters().renders, n as u64);
            held.push(presenter.latest().expect("a texture"));
        }
        let last = presenter.latest();
        presenter.frame(&keyed(4), &p);
        let counters = presenter.counters();
        assert_eq!(
            counters.renders, 3,
            "a fourth texture was drawn while all are held"
        );
        assert_eq!(counters.skipped, 1, "the skipped frame is counted");
        assert_eq!(counters.failures, 0, "a full pool is not a failure");
        assert_eq!(presenter.latest(), last, "the last texture stays");

        drop(held);
        assert!(
            pump_until(Duration::from_secs(10), || !lock(&presenter.releases)
                .is_empty()),
            "GDK never released a texture"
        );
        presenter.frame(&keyed(4), &p);
        let counters = presenter.counters();
        assert_eq!(counters.renders, 4, "released textures are reused");
        assert!(
            counters.memory.textures <= POOL_CAP as u32 + 1,
            "pool plus scene target, got {:?}",
            counters.memory
        );
    }

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh presenter_failure"]
    fn presenter_failure_keeps_the_last_texture() {
        crate::test_display::init_test_display();
        let size = (64, 32);
        let (mut presenter, font) = clear_presenter(size, 1.0);
        let p = params(size, 1.0, 0, RED, font);
        presenter.frame(&keyed(1), &p);
        let good = presenter.latest();
        presenter.renderer_mut().fail_next = Some(RenderError::Gl(
            tililix_render::types::GlError::Code(0x0502),
        ));
        presenter.frame(&keyed(2), &p);
        assert_eq!(presenter.counters().failures, 1);
        assert_eq!(
            presenter.latest(),
            good,
            "a failed frame keeps the last one"
        );
        presenter.frame(&keyed(2), &p);
        assert_eq!(presenter.counters().renders, 2, "the failed key is retried");
    }

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh presenter_context_loss"]
    fn presenter_context_loss_rebuilds_on_a_fresh_context() {
        crate::test_display::init_test_display();
        let size = (64, 32);
        let (mut presenter, font) = clear_presenter(size, 1.0);
        let p = params(size, 1.0, 0, RED, font);
        let snap = keyed(0);
        presenter.frame(&snap, &p);
        let before = app_gl().context();

        presenter.renderer_mut().fail_next =
            Some(RenderError::Gl(tililix_render::types::GlError::ContextLost));
        presenter.frame(&keyed(1), &p);
        assert_eq!(app_gl().generation(), 1, "the loss recreated the context");
        assert_ne!(app_gl().context(), before);
        assert_eq!(presenter.renderer_mut().context_lost_calls, 1);

        presenter.frame(&snap, &p);
        assert_eq!(
            presenter.counters().renders,
            2,
            "the unchanged key renders again"
        );
        assert_eq!(
            first_pixel(&presenter.latest().expect("a texture")),
            [255, 0, 0, 255]
        );
    }

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh presenter_lost_textures"]
    fn presenter_lost_textures_reach_the_renderer_when_released() {
        crate::test_display::init_test_display();
        let size = (64, 32);
        let (mut presenter, font) = clear_presenter(size, 1.0);
        let p = params(size, 1.0, 0, RED, font);
        presenter.frame(&keyed(1), &p);
        let shown = presenter.latest().expect("a texture");
        presenter.renderer_mut().fail_next =
            Some(RenderError::Gl(tililix_render::types::GlError::ContextLost));
        presenter.frame(&keyed(2), &p);
        assert_eq!(app_gl().generation(), 1, "the loss recreated the context");
        presenter.frame(&keyed(2), &p);
        assert_eq!(presenter.renderer_mut().lost.len(), 1, "lent at the loss");

        drop(shown);
        assert!(
            pump_until(Duration::from_secs(10), || !lock(&presenter.releases)
                .is_empty()),
            "GDK never released the lent texture"
        );
        presenter.frame(&keyed(3), &p);
        assert!(
            presenter.renderer_mut().lost.is_empty(),
            "the release of a lost texture never reached the renderer"
        );
    }

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh presenter_follows"]
    fn presenter_follows_a_recreation_another_pane_saw() {
        crate::test_display::init_test_display();
        let size = (64, 32);
        let (mut presenter, font) = clear_presenter(size, 1.0);
        let p = params(size, 1.0, 0, RED, font);
        let snap = snapshot_of(b"same");
        presenter.frame(&snap, &p);
        assert_eq!(
            app_gl().note_context_loss(),
            crate::gl_context::LossAction::Recreated
        );
        presenter.frame(&snap, &p);
        assert_eq!(
            presenter.renderer_mut().context_lost_calls,
            1,
            "old handles forgotten"
        );
        assert_eq!(
            presenter.counters().renders,
            2,
            "a new generation forces a render"
        );
    }

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh presenter_hide"]
    fn presenter_hide_keeps_only_the_last_texture() {
        crate::test_display::init_test_display();
        let size = (64, 32);
        let (mut presenter, font) = clear_presenter(size, 1.0);
        let p = params(size, 1.0, 0, RED, font);
        for n in 1..=3 {
            presenter.frame(&keyed(n), &p);
        }
        assert_eq!(presenter.counters().renders, 3, "three distinct frames");
        let shown = presenter.counters().memory;
        assert!(
            shown.textures >= 3,
            "pool and scene before hiding: {shown:?}"
        );
        let last = presenter.latest();

        presenter.set_visible(false);
        let hidden = presenter.counters().memory;
        assert_eq!(hidden.textures, 1, "{hidden:?}");
        assert_eq!(hidden.texture_bytes, 64 * 32 * 4, "{hidden:?}");
        assert_eq!(
            (
                hidden.row_state_bytes,
                hidden.instance_bytes,
                hidden.image_texture_bytes
            ),
            (0, 0, 0)
        );

        presenter.frame(&keyed(4), &p);
        assert_eq!(presenter.counters().renders, 3, "a hidden pane rendered");
        assert_eq!(
            presenter.latest(),
            last,
            "the last texture stays for thumbnails"
        );

        presenter.set_visible(true);
        presenter.frame(&keyed(3), &p);
        assert_eq!(
            presenter.counters().renders,
            4,
            "the first visible frame renders, same key"
        );
    }

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh presenter_drop"]
    fn presenter_drop_orphans_textures_gdk_still_holds() {
        crate::test_display::init_test_display();
        let size = (64, 32);
        let (mut presenter, font) = clear_presenter(size, 1.0);
        presenter.frame(&snapshot_of(b"x"), &params(size, 1.0, 0, RED, font));
        let still_shown = presenter.latest().expect("a texture");
        drop(presenter);
        assert_eq!(orphan_textures(), 1, "GDK still holds one texture");

        drop(still_shown);
        assert!(
            pump_until(Duration::from_secs(10), || ORPHANS.with(|orphans| orphans
                .borrow()
                .iter()
                .all(|orphan| !lock(&orphan.queue).is_empty()))),
            "GDK never released the orphan"
        );
        let (mut next, font) = clear_presenter(size, 1.0);
        next.frame(&snapshot_of(b"y"), &params(size, 1.0, 0, RED, font));
        assert_eq!(orphan_textures(), 0, "the released orphan was deleted");
    }

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh presenter_stops_after_a_fatal"]
    fn presenter_stops_after_a_fatal_loss() {
        crate::test_display::init_test_display();
        let size = (64, 32);
        let (mut presenter, font) = clear_presenter(size, 1.0);
        let p = params(size, 1.0, 0, RED, font);
        presenter.frame(&keyed(1), &p);
        let lost = || Some(RenderError::Gl(tililix_render::types::GlError::ContextLost));
        presenter.renderer_mut().fail_next = lost();
        presenter.frame(&keyed(2), &p);
        assert_eq!(app_gl().generation(), 1, "the first loss recreates");
        presenter.renderer_mut().fail_next = lost();
        presenter.frame(&keyed(3), &p);
        assert!(app_gl().is_fatal(), "a second loss within 10 s is fatal");

        let before = presenter.counters();
        // A tripwire: the renderer must not be asked again on the dead context.
        presenter.renderer_mut().fail_next = lost();
        for n in 4..8 {
            presenter.frame(&keyed(n), &p);
        }
        assert_eq!(
            presenter.counters(),
            before,
            "a fatal context is never drawn on"
        );
        assert!(
            presenter.renderer_mut().fail_next.is_some(),
            "the renderer was called"
        );
        presenter.set_visible(false);
        drop(presenter);
    }

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh presenter_orphans_after_the_last"]
    fn presenter_orphans_after_the_last_pane_are_deleted_on_release() {
        crate::test_display::init_test_display();
        let size = (64, 32);
        let (mut presenter, font) = clear_presenter(size, 1.0);
        presenter.frame(&snapshot_of(b"x"), &params(size, 1.0, 0, RED, font));
        let still_shown = presenter.latest().expect("a texture");
        drop(presenter);
        assert_eq!(orphan_textures(), 1, "GDK still holds one texture");

        // No presenter is left to touch GL: the release alone must get it deleted.
        drop(still_shown);
        assert!(
            pump_until(Duration::from_secs(1), || orphan_textures() == 0),
            "the orphan outlived its release"
        );
    }

    /// Only the renderer's typed stops fail a key, whatever their message says; lost contexts,
    /// pool misses and other shader errors leave the keys alone.
    #[test]
    fn only_the_typed_stops_fail_a_key() {
        let slot_stopped = |m: &str| {
            RenderError::Gl(GlError::ShaderFailed {
                slot: SlotId(3),
                message: m.into(),
            })
        };
        let stack_stopped = |m: &str| RenderError::Gl(GlError::StackFailed(m.into()));
        assert!(is_chain_failure(&slot_stopped("out of graphics memory")));
        assert!(
            is_chain_failure(&stack_stopped("")),
            "the wording is not the contract"
        );
        let shader = |m: &str| RenderError::Gl(GlError::Shader(m.into()));
        assert!(!is_chain_failure(&shader(
            "shader stopped in this pane: GL error 0x505"
        )));
        assert!(!is_chain_failure(&RenderError::Gl(GlError::ContextLost)));
        assert!(!is_chain_failure(&RenderError::PoolExhausted));
    }

    /// A one-shader stack frame of `shader` at animation step `anim_seq`, pane time `ms`.
    fn stack_frame(shader: ShaderId, anim_seq: u64, ms: u64) -> ShaderFrame {
        ShaderFrame {
            stack: vec![StackEntry {
                slot: SlotId(1),
                shader,
            }],
            anim_seq,
            frame_time: Duration::from_millis(ms),
            now_us: i64::try_from(ms).unwrap_or(i64::MAX).saturating_mul(1_000),
            inputs: PaneInputs::default(),
            age: tililix_render::types::AgeInputs::default(),
        }
    }

    /// A frame carrying a linked chain renders through it and counts as a shader render; its
    /// time alone is no new frame, its animation step is.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh presenter_shaded"]
    fn presenter_shaded_frames_go_through_the_chain() {
        crate::test_display::init_test_display();
        let app = app_gl();
        app.make_current();
        let shader = app
            .shaders()
            .request(&app.gl(), &corpus_source("uniform_probe.glsl"));
        assert!(pump_until(Duration::from_secs(10), || {
            app.make_current();
            let gl = app.gl();
            let mut library = app.shaders();
            library.poll(&gl);
            library.program(shader).is_some()
        }));
        let mut presenter = InlinePresenter::new(Rc::clone(&app));
        let font = presenter
            .set_font(&font_spec(1.0), &[], true)
            .expect("the test font");
        presenter.resize((64, 32), 1.0);
        let snap = snapshot_of(b"hi");
        let mut p = params((64, 32), 1.0, 0, RED, font);
        presenter.frame(&snap, &p);
        assert_eq!(
            presenter.counters().shader_renders,
            0,
            "no chain: the plain path"
        );

        let step = |anim_seq, ms| stack_frame(shader, anim_seq, ms);
        p.shader = Some(step(0, 0));
        presenter.frame(&snap, &p);
        let c = presenter.counters();
        assert_eq!((c.renders, c.shader_renders), (2, 1));
        assert_eq!(c.last_stats.shader_passes, 1);

        p.shader = Some(step(0, 500));
        presenter.frame(&snap, &p);
        assert_eq!(
            presenter.counters().renders,
            2,
            "time alone is not a new frame"
        );
        p.shader = Some(step(1, 500));
        presenter.frame(&snap, &p);
        assert_eq!(
            presenter.counters().shader_renders,
            2,
            "an animation step renders"
        );

        drop(presenter);
        app.make_current();
        app.shaders().release(&app.gl(), shader);
    }
    /// A shaded frame whose very first attempt loses the context (an endless-loop shader the
    /// driver reset) still marks shaders as having run, so a fatal loss names them.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh presenter_shaded_loss"]
    fn presenter_shaded_loss_on_the_first_frame_names_shaders() {
        crate::test_display::init_test_display();
        let app = app_gl();
        app.make_current();
        let shader = app
            .shaders()
            .request(&app.gl(), &corpus_source("uniform_probe.glsl"));
        assert!(pump_until(Duration::from_secs(10), || {
            app.make_current();
            let gl = app.gl();
            let mut library = app.shaders();
            library.poll(&gl);
            library.program(shader).is_some()
        }));
        let size = (64, 32);
        let (mut presenter, font) = clear_presenter(size, 1.0);
        assert!(!crate::gl_context::shaders_ran(), "nothing ran yet");
        let mut p = params(size, 1.0, 0, RED, font);
        p.shader = Some(stack_frame(shader, 0, 0));
        presenter.renderer_mut().fail_next = Some(RenderError::Gl(GlError::ContextLost));
        presenter.frame(&snapshot_of(b"loop"), &p);
        assert_eq!(presenter.counters().renders, 0, "the frame failed");
        assert!(
            crate::gl_context::shaders_ran(),
            "the alert of a fatal loss names custom shaders"
        );
        drop(presenter);
        app.make_current();
        app.shaders().release(&app.gl(), shader);
    }

    /// A shaded frame that fails short of failing its chain asks for one more frame (a still
    /// pane would otherwise keep its old frame); the retries stop at the chain's failure limit.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh presenter_shaded_failure"]
    fn presenter_shaded_failure_asks_for_another_frame() {
        use tililix_render::frame::SHADER_FAILURE_LIMIT;
        crate::test_display::init_test_display();
        let app = app_gl();
        app.make_current();
        let shader = app
            .shaders()
            .request(&app.gl(), &corpus_source("uniform_probe.glsl"));
        assert!(pump_until(Duration::from_secs(10), || {
            app.make_current();
            let gl = app.gl();
            let mut library = app.shaders();
            library.poll(&gl);
            library.program(shader).is_some()
        }));
        let size = (64, 32);
        let (mut presenter, font) = clear_presenter(size, 1.0);
        let wakes = Arc::new(std::sync::atomic::AtomicU32::new(0));
        let counted = Arc::clone(&wakes);
        presenter.set_waker(Arc::new(move || {
            counted.fetch_add(1, Ordering::SeqCst);
        }));
        let snap = snapshot_of(b"still");
        let mut p = params(size, 1.0, 0, RED, font);
        p.shader = Some(stack_frame(shader, 0, 0));
        presenter.frame(&snap, &p);
        assert_eq!(presenter.counters().renders, 1);

        let gl_error = || RenderError::Gl(GlError::Code(0x0505));
        let mut p2 = p.clone();
        p2.shader = Some(stack_frame(shader, 1, 0));
        for attempt in 1..=SHADER_FAILURE_LIMIT + 2 {
            presenter.renderer_mut().fail_next = Some(gl_error());
            presenter.frame(&snap, &p2);
            let expected = attempt.min(SHADER_FAILURE_LIMIT - 1);
            assert_eq!(
                wakes.load(Ordering::SeqCst),
                expected,
                "failure {attempt}: one more frame asked for each, below the limit"
            );
        }
        presenter.frame(&snap, &p2);
        assert_eq!(
            presenter.counters().renders,
            2,
            "the retried frame rendered"
        );
        presenter.renderer_mut().fail_next = Some(gl_error());
        p2.shader = Some(stack_frame(shader, 2, 0));
        presenter.frame(&snap, &p2);
        assert_eq!(
            wakes.load(Ordering::SeqCst),
            SHADER_FAILURE_LIMIT,
            "a success starts the retries over"
        );

        presenter.renderer_mut().fail_next = Some(gl_error());
        presenter.frame(&snap, &params(size, 1.0, 0, RED, font));
        assert_eq!(
            wakes.load(Ordering::SeqCst),
            SHADER_FAILURE_LIMIT,
            "an unshaded failure asks for nothing"
        );

        drop(presenter);
        app.make_current();
        app.shaders().release(&app.gl(), shader);
    }

    /// A family only the presenter's own system loads, at a size no pane uses.
    fn own_spec() -> FontSpec {
        FontSpec::new(
            "Fira Mono",
            13.0,
            96.0,
            1.0,
            tililix_render::types::FontRenderOptions::default(),
        )
    }

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh presenter_probe_metrics"]
    fn presenter_probe_metrics_measures_without_changing_the_font() {
        crate::test_display::init_test_display_with_test_fonts();
        let (mut presenter, font) = clear_presenter((200, 40), 1.0);
        let bigger = FontSpec::new(
            "Monospace",
            22.0,
            96.0,
            1.0,
            tililix_render::types::FontRenderOptions::default(),
        );
        let probed = presenter.probe_metrics(&bigger).expect("a measurable font");
        assert!(probed.height > font.metrics.height, "{probed:?}");
        assert_eq!(
            presenter.metrics(),
            Some(font.metrics),
            "the pane's own font is untouched"
        );
        // A font the presenter cannot load is refused, like `set_font` does.
        test_support::refuse_family(Some("Monospace"));
        let refused = presenter.probe_metrics(&bigger);
        test_support::refuse_family(None);
        assert!(refused.is_err(), "a refused family is refused");
    }

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh presenter_own_fonts_leave"]
    fn presenter_own_fonts_leave_the_app_system_untouched() {
        crate::test_display::init_test_display_with_test_fonts();
        let app = app_gl();
        let before = app.fonts().entry_count();
        let mut presenter = InlinePresenter::with_own_fonts(Rc::clone(&app));
        assert_eq!(presenter.font_entries(), Some(0));
        let font = presenter
            .set_font(&own_spec(), &[], true)
            .expect("the test font");
        let size = (200, 40);
        presenter.resize(size, 1.0);
        presenter.frame(&snapshot_of(b"own"), &params(size, 1.0, 0, RED, font));
        assert_eq!(presenter.counters().renders, 1);
        assert_eq!(presenter.font_entries(), Some(1));
        assert_eq!(
            app.fonts().entry_count(),
            before,
            "the app's font system gained an entry"
        );
        let (pane, _) = clear_presenter((64, 32), 1.0);
        assert_eq!(
            pane.font_entries(),
            None,
            "panes draw with the app's system"
        );
    }

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh presenter_own_fonts_drop"]
    fn presenter_own_fonts_drop_deletes_their_atlases() {
        crate::test_display::init_test_display_with_test_fonts();
        let mut presenter = InlinePresenter::with_own_fonts(app_gl());
        let font = presenter
            .set_font(&own_spec(), &[], true)
            .expect("the test font");
        let size = (200, 40);
        presenter.resize(size, 1.0);
        presenter.frame(&snapshot_of(b"atlas"), &params(size, 1.0, 0, RED, font));
        let grid = presenter.grid_id().expect("a grid");
        assert!(released_atlases().is_empty());
        drop(presenter);
        assert_eq!(released_atlases(), [grid]);
    }

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh presenter_own_fonts_reload"]
    fn presenter_own_fonts_reload_on_a_fontconfig_change() {
        crate::test_display::init_test_display_with_test_fonts();
        let app = app_gl();
        let mut presenter = InlinePresenter::with_own_fonts(Rc::clone(&app));
        let size = (200, 40);
        presenter.resize(size, 1.0);
        let snap = snapshot_of(b"one");
        let font = presenter
            .set_font(&own_spec(), &[], true)
            .expect("the test font");
        presenter.frame(&snap, &params(size, 1.0, 0, RED, font));
        let first = presenter.grid_id().expect("a grid");

        presenter.fontconfig_changed();
        assert_eq!(released_atlases(), [first]);
        assert_eq!(presenter.font_entries(), Some(0));
        assert_eq!(presenter.metrics(), None, "nothing to draw until set_font");
        presenter.frame(&snap, &params(size, 1.0, 0, RED, font));
        assert_eq!(presenter.counters().renders, 1, "drew with a dead grid");

        let font = presenter
            .set_font(&own_spec(), &[], true)
            .expect("the test font");
        assert_ne!(presenter.grid_id(), Some(first), "a fresh entry");
        presenter.frame(&snap, &params(size, 1.0, 0, RED, font));
        assert_eq!(presenter.counters().renders, 2);

        assert_eq!(
            app.note_context_loss(),
            crate::gl_context::LossAction::Recreated
        );
        presenter.frame(&snap, &params(size, 1.0, 0, RED, font));
        assert_eq!(
            presenter.counters().renders,
            3,
            "a recreation redraws with the own system"
        );
    }

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh presenter_app_fonts_ignore"]
    fn presenter_app_fonts_ignore_a_fontconfig_change() {
        crate::test_display::init_test_display();
        let size = (64, 32);
        let (mut presenter, font) = clear_presenter(size, 1.0);
        let snap = snapshot_of(b"app");
        let p = params(size, 1.0, 0, RED, font);
        presenter.frame(&snap, &p);
        presenter.fontconfig_changed();
        assert_eq!(
            presenter.metrics(),
            Some(font.metrics),
            "the app reloads pane fonts itself"
        );
        presenter.frame(&snap, &p);
        assert_eq!(presenter.counters().reused, 1, "nothing changed for a pane");
    }
}
