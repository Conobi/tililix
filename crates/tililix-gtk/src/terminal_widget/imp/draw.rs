//! The pane's GL surface: its frame func (snapshot refresh, `FrameParams`),
//! the bench frame hooks, and the synchronized-output hold.

use glib::subclass::prelude::*;
use gtk4::prelude::*;
use std::cell::{Cell, OnceCell, Ref, RefCell};
#[cfg(test)]
use std::sync::atomic::{AtomicBool, Ordering};
#[cfg(test)]
use std::sync::Arc;
use std::time::{Duration, Instant};
use tililix_core::bench::LockSite;
use tililix_core::preedit::{PreeditInput, PreeditStyle};
use tililix_core::{PaneBackground, ShaderAnimation};
use tililix_engine::readers::frame::{Pending, ViewRequest};
use tililix_engine::readers::selection::Synced;
use tililix_engine::storage::ViewTop;
use tililix_render::compat::{CursorShape, Snapshot};
use tililix_render::types::{
    CauseSet, FeatureSetId, FrameParams, PreeditOverlay, PreeditOverlayCell, SearchColors,
    ShaderFrame, SrgbAlpha, StackEntry, UnfocusedEffects,
};
use tililix_term::hold::{self, HoldDecision, RefreshPlan, HOLD_TIMEOUT};
use tililix_term::pacing::Route;
use tililix_term::shared::{DrawLockPolicy, LockMode, LockOutcome, TryLock};
use tililix_term::term::Term;

use super::controllers::GridSize;
use crate::pane_surface::{PaneSurface, SurfaceGeometry};
use crate::presenter::{InlinePresenter, Presenter};
use crate::shaders::{AnimationDriver, SettleSpec, WakeAction};

/// Per-pane drawing state: the snapshot the surface draws, the terminal's
/// render handle, and the font and grid the surface was last sized with.
#[derive(Default)]
pub(in crate::terminal_widget) struct FrameState {
    /// Main-thread copy of the terminal frame; drawn and hit-tested with no lock held.
    pub(in crate::terminal_widget) snapshot: RefCell<Snapshot>,
    /// A frame was captured at least once since the last `release_snapshot`: a hold may
    /// keep it.
    pub(in crate::terminal_widget) drawn: Cell<bool>,
    /// The grid size `(rows, cols)` of the last capture, for `size_changed`.
    pub(in crate::terminal_widget) last_size: Cell<(u16, u16)>,
    /// Origin of the millisecond clock frames are captured with.
    pub(in crate::terminal_widget) clock: OnceCell<Instant>,
    /// Feed count of the snapshot the last draw painted; the wake callback
    /// queues a draw only when more output was fed since. Only a draw that
    /// copied the terminal updates it: a hidden or held draw leaves it, so
    /// the output it did not show still gets its frame. A skipped draw
    /// (`Refresh::Skipped`) leaves it too.
    pub(in crate::terminal_widget) painted_fed: Cell<u64>,
    /// Feed count when the focused pane's first unanswered input was written;
    /// cleared once a paint holds a later feed (its echo) or the pane loses
    /// the keyboard.
    pub(in crate::terminal_widget) echo_fed: Cell<Option<u64>>,
    /// One-shot timer that queues a draw at the active hold's deadline, with the hold start it
    /// was armed for.
    pub(in crate::terminal_widget) hold_deadline: RefCell<Option<(glib::SourceId, Instant)>>,
    /// An idle that syncs the scrollbar and pointer from the snapshot is queued.
    pub(in crate::terminal_widget) chrome_sync_queued: Cell<bool>,
    /// The font the presenter last accepted; `None` until one was.
    pub(in crate::terminal_widget) font: Cell<Option<AppliedFont>>,
    /// The grid the terminal and the PTY were last resized to.
    pub(in crate::terminal_widget) grid: Cell<Option<GridSize>>,
    /// The fallback colour last handed to the surface.
    pub(in crate::terminal_widget) fallback: Cell<Option<SrgbAlpha>>,
    /// The profile and animation mode of the pane's shaders; `None` without a profile.
    pub(in crate::terminal_widget) shader: RefCell<Option<PaneShader>>,
    /// Moves at every animation step, so an animating pane's frame key changes.
    pub(in crate::terminal_widget) anim_seq: Cell<u64>,
    /// Frame-clock time (µs) of the pane's first drawn frame: the origin of its shader time,
    /// never reset by focus, hide, reload or profile switch.
    pub(in crate::terminal_widget) first_frame_us: Cell<Option<i64>>,
    /// What shaders read that GTK knows: event times, hashes, mouse, layout, context colours.
    pub(in crate::terminal_widget) shader_inputs: RefCell<crate::shader_inputs::PaneTrack>,
    /// The surface tick that steps a focused shader pane every frame.
    pub(in crate::terminal_widget) anim_tick: RefCell<Option<gtk4::TickCallbackId>>,
    /// The window whose 30 Hz slow tick steps this unfocused `always` pane.
    pub(in crate::terminal_widget) paced_by: RefCell<Option<glib::WeakRef<crate::window::Window>>>,
    /// The running burst's end timer: a wake event animates a still pane for `BURST`.
    pub(in crate::terminal_widget) burst: RefCell<Option<glib::SourceId>>,
    /// Frame-clock µs until which the pane keeps drawing so that cell-age effects finish;
    /// `None` while no declared birth is settling. It only moves later while set.
    pub(in crate::terminal_widget) settle: Cell<Option<i64>>,
    /// The one settle timer, with the deadline it fires at.
    pub(in crate::terminal_widget) settle_timer: RefCell<Option<(glib::SourceId, i64)>>,
    /// The settle spec of the stack it was read for: read again only when the frame's stack
    /// differs, not on every frame with births.
    pub(in crate::terminal_widget) settle_spec: RefCell<Option<(Vec<StackEntry>, SettleSpec)>>,
    /// The deadline the final settle frame must reach: set when settling ends at its timer,
    /// taken by the next drawn frame.
    pub(in crate::terminal_widget) settle_final: Cell<Option<i64>>,
    /// Every cause the presenter reported so far (tests).
    #[cfg(test)]
    pub(in crate::terminal_widget) births_seen: Cell<CauseSet>,
    /// What the shader icon was last decided from: (a shader runs and the pane is its tab's
    /// focused pane, the pane has the keyboard focus).
    pub(in crate::terminal_widget) shader_icon: Cell<(bool, bool)>,
    /// Whether the next draw may give up on the terminal lock (one skip, then a blocking draw).
    pub(in crate::terminal_widget) lock_policy: Cell<DrawLockPolicy>,
    /// The kept snapshot can stand in for a skipped copy: false until the first copy, after
    /// a hide freed it, and when the resize copy could not run.
    pub(in crate::terminal_widget) snapshot_usable: Cell<bool>,
    /// Each draw's and resize's use of the terminal lock, and each skip's follow-up, as labels (tests).
    #[cfg(test)]
    pub(in crate::terminal_widget) lock_uses: RefCell<Vec<&'static str>>,
    /// Snapshot refreshes so far (tests count copies with it).
    #[cfg(test)]
    pub(in crate::terminal_widget) refreshes: Cell<u64>,
    /// Draws the wake callback asked for (tests).
    #[cfg(test)]
    pub(in crate::terminal_widget) wake_draws: Cell<u64>,
    /// Draws shader wakes asked for (tests).
    #[cfg(test)]
    pub(in crate::terminal_widget) shader_wake_draws: Cell<u64>,
    /// Params of the first frame handed to the presenter (tests).
    #[cfg(test)]
    pub(in crate::terminal_widget) first_params: RefCell<Option<FrameParams>>,
    /// Params of the latest frame handed to the presenter (tests).
    #[cfg(test)]
    pub(in crate::terminal_widget) last_params: RefCell<Option<FrameParams>>,
}

/// What the presenter accepted at the last `set_font`: the interned feature
/// set, the ligature switch and the scale last applied (a scale change needs a
/// new registry entry; a font refused at a new scale keeps the old entry but
/// records the scale, so it is not retried at every resize). The cell metrics
/// stay in the presenter, the only copy.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(in crate::terminal_widget) struct AppliedFont {
    pub(in crate::terminal_widget) feature_set: FeatureSetId,
    pub(in crate::terminal_widget) ligatures: bool,
    pub(in crate::terminal_widget) scale: f64,
}

/// What the pane's profile asks of the shader registry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::terminal_widget) struct PaneShader {
    /// The profile whose list the pane runs.
    pub(in crate::terminal_widget) profile: String,
    pub(in crate::terminal_widget) animation: ShaderAnimation,
}

/// The widget-owned half of a frame, gathered before the snapshot is read.
#[derive(Debug, Clone, PartialEq)]
pub(in crate::terminal_widget) struct FrameInputs {
    pub(in crate::terminal_widget) geometry: SurfaceGeometry,
    /// Interned by the presenter for the applied font and switches.
    pub(in crate::terminal_widget) feature_set: FeatureSetId,
    pub(in crate::terminal_widget) ligatures: bool,
    pub(in crate::terminal_widget) focused: bool,
    /// The pane's find card has the keys: the pane looks focused, the
    /// cursor is hollow and does not blink.
    pub(in crate::terminal_widget) card_focused: bool,
    /// False during the off half of a blinking cursor.
    pub(in crate::terminal_widget) blink_on: bool,
    /// RGBA in `0..=1`, as `set_selection_color` stores it.
    pub(in crate::terminal_widget) selection: (f64, f64, f64, f64),
    pub(in crate::terminal_widget) hovered_url: Vec<(usize, usize, usize)>,
    /// Unfocused (transparency, desaturation) from the appearance config.
    pub(in crate::terminal_widget) unfocused: (f64, f64),
    /// The pushed pane background; `None` before the first push.
    pub(in crate::terminal_widget) background: Option<PaneBackground>,
    /// Global `background_opacity`; read only for the fallback background.
    pub(in crate::terminal_widget) opacity: f64,
    /// Set by the frame after the snapshot is read; `None` draws the plain path.
    pub(in crate::terminal_widget) shader: Option<ShaderFrame>,
    /// The input method's composition; laid out at the cursor by `frame_params`.
    pub(in crate::terminal_widget) preedit: Option<PreeditInput>,
}

/// The frame's params. The default background is always filled: the pushed
/// value, else the snapshot's default background at the global opacity, so a
/// pane drawn before the tab pushed its colour never shows stale defaults.
pub(in crate::terminal_widget) fn frame_params(
    snap: &Snapshot,
    inputs: &FrameInputs,
) -> FrameParams {
    use tililix_render::types::CursorStyle;
    // The keys are in the terminal (cursor shape, blink) or in its card (the
    // pane still looks focused: no fade).
    let keys_here = inputs.focused;
    let focused = keys_here || inputs.card_focused;
    let cursor = snap.cursor();
    let background = inputs.background.unwrap_or_else(|| {
        let bg = snap.colors().bg;
        tililix_core::pane_background(
            tililix_core::HexColor {
                r: bg.r,
                g: bg.g,
                b: bg.b,
            },
            None,
            inputs.opacity,
        )
    });
    let (transparency, desaturation) = if focused {
        (0.0, 0.0)
    } else {
        inputs.unfocused
    };
    FrameParams {
        size_px: inputs.geometry.size_px,
        scale: inputs.geometry.scale,
        top_inset_px: inputs.geometry.top_inset_px,
        focused,
        cursor_visible: cursor
            .is_some_and(|c| c.visible && (!keys_here || !c.blinking || inputs.blink_on)),
        cursor_style: if keys_here {
            cursor.map_or(CursorStyle::Block, |c| frame_cursor_style(c.shape))
        } else {
            CursorStyle::Hollow
        },
        selection_color: srgb_alpha(inputs.selection),
        hovered_url: inputs.hovered_url.clone(),
        unfocused: UnfocusedEffects {
            transparency: transparency as f32,
            desaturation: desaturation as f32,
        },
        background: SrgbAlpha {
            rgb: [background.rgb.r, background.rgb.g, background.rgb.b],
            alpha: background.alpha,
        },
        ligatures: inputs.ligatures,
        feature_set: inputs.feature_set,
        preedit: inputs
            .preedit
            .as_ref()
            .and_then(|input| preedit_overlay(input, snap)),
        search_colors: SearchColors::default(),
        shader: inputs.shader.clone(),
    }
}

/// The composition laid out at the cursor cell by core's rules (one row, shifted left at
/// the right edge, scrolled to keep the caret), as the renderer's overlay. Drawn whatever
/// the cursor's DECTCEM visibility, and re-laid out every frame, so it follows the cursor
/// across screen switches, resizes and font zoom. None while the cursor is outside the
/// viewport or nothing of the text is visible.
fn preedit_overlay(input: &PreeditInput, snap: &Snapshot) -> Option<PreeditOverlay> {
    let cursor = snap
        .cursor()
        .filter(|c| c.row < snap.rows() && c.col < snap.cols())?;
    let row = u16::try_from(cursor.row).ok()?;
    let col = u16::try_from(cursor.col).ok()?;
    let cols = u16::try_from(snap.cols()).unwrap_or(u16::MAX);
    let layout = tililix_core::preedit::layout(input, col, cols);
    if layout.cells.is_empty() {
        return None;
    }
    Some(PreeditOverlay {
        row,
        cells: layout
            .cells
            .into_iter()
            .map(|cell| PreeditOverlayCell {
                col: cell.col,
                width: cell.width,
                text: cell.text,
                active: cell.style == PreeditStyle::Active,
            })
            .collect(),
        caret_col: layout.caret_col,
    })
}

/// The renderer's cursor style for a DECSCUSR shape.
fn frame_cursor_style(shape: CursorShape) -> tililix_render::types::CursorStyle {
    use tililix_render::types::CursorStyle;
    match shape {
        CursorShape::Bar => CursorStyle::Bar,
        CursorShape::Block => CursorStyle::Block,
        CursorShape::Underline => CursorStyle::Underline,
        CursorShape::BlockHollow => CursorStyle::Hollow,
    }
}

/// `0..=1` RGBA → straight sRGB bytes and an alpha.
fn srgb_alpha((r, g, b, a): (f64, f64, f64, f64)) -> SrgbAlpha {
    let byte = |v: f64| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
    SrgbAlpha {
        rgb: [byte(r), byte(g), byte(b)],
        alpha: a.clamp(0.0, 1.0) as f32,
    }
}

/// The configured `background_opacity` (1 on a display without a compositor); core's
/// default outside an application.
fn global_background_opacity() -> f64 {
    gio::Application::default()
        .and_then(|app| app.downcast::<crate::application::Application>().ok())
        .map_or(
            tililix_core::AppearanceConfig::default().background_opacity,
            |app| {
                crate::application::effective_background_opacity(
                    app.config().appearance.background_opacity,
                )
            },
        )
}

/// What one snapshot refresh did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::terminal_widget) enum Refresh {
    /// Copied; carries the feed count the copy holds.
    Copied(u64),
    /// A mode-2026 hold froze the frame: no lock was taken, nothing captured.
    Held,
    /// Try-lock timed out: the kept snapshot is drawn and a redraw re-requested.
    Skipped,
    /// The terminal was not read (no handle, refused lock).
    NotRead,
}

/// How a skipped draw asks for its next frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SkipFollowUp {
    /// Like new output, through `request_output_draw`.
    Routed,
    /// A plain `queue_draw`: the skipped draw was the one meant to end a hold.
    Direct,
}

/// `Direct` when a hold is active and at or past `HOLD_TIMEOUT` at `now` (its blocking retry
/// then ends it on the next frame); `Routed` otherwise.
fn skip_follow_up(held_since: Option<Instant>, now: Instant) -> SkipFollowUp {
    match hold::decide(held_since, now, false) {
        HoldDecision::End => SkipFollowUp::Direct,
        HoldDecision::Keep => SkipFollowUp::Routed,
    }
}

/// A draw's use of the terminal lock as the tests read it.
#[cfg(test)]
fn lock_use_label(mode: Option<LockMode>, refresh: Refresh) -> &'static str {
    match (mode, refresh) {
        (None, Refresh::Held) => "no-lock:held",
        (_, Refresh::NotRead) | (None, _) => "not-read",
        (Some(LockMode::Try(_)), Refresh::Copied(_)) => "try:copied",
        (Some(LockMode::Try(_)), Refresh::Skipped) => "try:skipped",
        (Some(LockMode::Block), Refresh::Copied(_)) => "block:copied",
        (Some(LockMode::Block), Refresh::Skipped) => "block:skipped",
        (Some(_), Refresh::Held) => "not-read",
    }
}

impl super::TerminalWidget {
    /// Creates the pane's `PaneSurface` on an inline GL presenter (the surface
    /// registers itself for a redraw after a GL context recreation), wires its
    /// bench frame hooks, frame func and geometry func, and parents it. Called
    /// once, from `constructed`.
    pub(super) fn install_surface(&self) {
        let widget = self.obj();
        let app_gl = crate::gl_context::app_gl()
            .expect("Application::startup creates the GL context before any terminal");
        let surface = PaneSurface::new(Box::new(InlinePresenter::new(app_gl)));
        // The surface sets its own "text" cursor and expands.
        surface.set_parent(&*widget);

        // Bench: log each painted frame at the end of the frame
        // (after-paint), on whichever frame clock the pane is realized with.
        #[cfg(feature = "bench")]
        {
            let weak = widget.downgrade();
            surface.connect_realize(move |surface| {
                let (Some(widget), Some(clock)) = (weak.upgrade(), surface.frame_clock()) else {
                    return;
                };
                let weak_inner = widget.downgrade();
                let handler = clock.connect_after_paint(move |clock| {
                    if let Some(widget) = weak_inner.upgrade() {
                        let imp = widget.imp();
                        imp.bench
                            .borrow_mut()
                            .on_after_paint(imp.pane_number.get(), clock);
                    }
                });
                crate::bench::watch_paint(&clock);
                widget.imp().bench.borrow_mut().watch_frames(clock, handler);
            });
            let weak = widget.downgrade();
            surface.connect_unrealize(move |_| {
                if let Some(widget) = weak.upgrade() {
                    widget.imp().bench.borrow_mut().unwatch_frames();
                }
            });
        }

        let weak = widget.downgrade();
        surface.set_frame_func(move |surface, presenter| {
            if let Some(widget) = weak.upgrade() {
                #[cfg(feature = "bench")]
                let start = crate::bench::pane_mark();
                widget.imp().draw_frame(surface, presenter);
                #[cfg(feature = "bench")]
                crate::bench::pane_draw_end(start);
            }
        });
        let weak = widget.downgrade();
        surface.set_geometry_func(move |_, geometry| {
            if let Some(widget) = weak.upgrade() {
                widget.imp().on_geometry(geometry);
                widget.queue_tab_shader_layout();
            }
        });
        *self.surface.borrow_mut() = Some(surface);
    }

    /// One frame, from inside the surface's `snapshot()`: refreshes the
    /// snapshot, builds the params and hands both to the presenter, which
    /// renders only when the frame key moved. No lock is held while it renders.
    fn draw_frame(&self, surface: &PaneSurface, presenter: &mut dyn Presenter) {
        // Mapped but its toplevel is suspended or minimized: nobody sees
        // this frame, so neither copy nor paint it. Nothing is copied, so
        // `painted_fed` keeps the last painted count and the wake still
        // draws newer output once the pane shows again.
        if !self.is_visible() {
            return;
        }
        let refresh = self.refresh_snapshot();
        if let Refresh::Copied(fed) = refresh {
            self.frame.painted_fed.set(fed);
            self.note_echo_painted(fed);
            self.queue_sync_from_snapshot();
        }
        // After the refresh: the frame logs the echo count of the snapshot it paints.
        #[cfg(feature = "bench")]
        if let Some(clock) = surface.frame_clock() {
            self.bench.borrow_mut().on_draw(clock.frame_counter());
        }
        let Some(inputs) = self.frame_inputs(surface.geometry()) else {
            return;
        };
        let snap = self.snapshot();
        let mut params = frame_params(&snap, &inputs);
        params.shader = self.shader_frame(surface, snap.generation());
        // What the surface paints where the texture does not reach (stale
        // size during a resize) and for a hidden pane with no frame yet. The
        // setter queues a draw, so it runs only when the colour moved.
        if self.frame.fallback.replace(Some(params.background)) != Some(params.background) {
            surface.set_fallback_background(params.background);
        }
        #[cfg(feature = "bench")]
        let (renders, start) = (presenter.counters().renders, crate::bench::pane_mark());
        presenter.frame(&snap, &params);
        // Only frames the presenter actually built reach the sink.
        #[cfg(feature = "bench")]
        {
            let counters = presenter.counters();
            crate::bench::pane_frame_end(start, counters.renders > renders);
            if counters.renders > renders {
                crate::bench::record_frame(
                    self.pane_number.get(),
                    Duration::from_nanos(counters.last_cpu_ns),
                    &counters.last_stats,
                );
            }
        }
        let births = presenter.take_births();
        self.note_births(
            births,
            params
                .shader
                .as_ref()
                .map(|shader| (shader.now_us, &shader.stack[..])),
        );
        #[cfg(test)]
        {
            self.frame
                .first_params
                .borrow_mut()
                .get_or_insert_with(|| params.clone());
            *self.frame.last_params.borrow_mut() = Some(params);
        }
    }

    /// The widget-owned inputs of the next frame; `None` before the first font.
    fn frame_inputs(&self, geometry: SurfaceGeometry) -> Option<FrameInputs> {
        let font = self.frame.font.get()?;
        let background = self.pane_background.get();
        Some(FrameInputs {
            geometry,
            feature_set: font.feature_set,
            ligatures: font.ligatures,
            focused: self.focus.has_focus.get(),
            card_focused: self.search.card_focused.get(),
            blink_on: self.focus.cursor_blink_visible.get(),
            selection: self.selection_color.get(),
            hovered_url: self
                .sel
                .hovered_url
                .borrow()
                .as_ref()
                .map(|h| h.spans.clone())
                .unwrap_or_default(),
            unfocused: (
                self.config_unfocused_text_transparency.get(),
                self.config_unfocused_text_desaturation.get(),
            ),
            background,
            // Only the fallback reads it, and reading the config clones it.
            opacity: if background.is_some() {
                1.0
            } else {
                global_background_opacity()
            },
            shader: None,
            preedit: self.preedit(),
        })
    }

    /// Tells the surface whether the pane can be seen: a hidden one keeps only
    /// its last texture and renders nothing.
    pub(super) fn set_surface_visible(&self, visible: bool) {
        if let Some(surface) = self.surface.borrow().as_ref() {
            surface.set_render_visible(visible);
        }
    }

    /// Requests a frame of the pane surface. A `queue_draw` on the outer widget
    /// would not re-run the surface's `snapshot()`, so every redraw comes here.
    pub(in crate::terminal_widget) fn queue_draw(&self) {
        if let Some(surface) = self.surface.borrow().as_ref() {
            surface.queue_draw();
        }
    }

    /// The pane runs `profile`'s shaders (`None`: none). Moves its registration when the
    /// profile changed (the registry reads the list and replaces the stack once it settled),
    /// then redraws.
    pub(in crate::terminal_widget) fn set_shader(
        &self,
        profile: Option<String>,
        animation: ShaderAnimation,
    ) {
        let next = profile.map(|profile| PaneShader { profile, animation });
        let previous = self.frame.shader.replace(next.clone());
        if previous == next {
            return;
        }
        let previous_profile = previous.map(|p| p.profile);
        let next_profile = next.map(|p| p.profile);
        if previous_profile != next_profile {
            let registry = crate::shaders::registry();
            let widget = self.obj();
            match &next_profile {
                Some(profile) => registry.attach(profile, &widget),
                None => registry.detach(&widget),
            }
        }
        self.update_animation();
        self.queue_draw();
    }

    /// Starts or stops the pane's shader animation. It decides from the running stack, the
    /// visibility sample, the profile's mode and a running burst or settle: the surface's
    /// tick while focused, the window's slow tick while unfocused with `always`, bursting or
    /// settling, nothing otherwise. A hidden pane, or one under Off, ends any settle.
    pub(in crate::terminal_widget) fn update_animation(&self) {
        let running = crate::shaders::registry().pane_running(&self.obj());
        let mode = self.animation_mode();
        let vis = self.visibility_sample();
        if !crate::shaders::settle_allowed(vis, mode) {
            self.end_settle();
        }
        let bursting = self.frame.burst.borrow().is_some() || self.frame.settle.get().is_some();
        let driver = crate::shaders::animation_driver(running, vis, mode, bursting);
        self.set_frame_tick(driver == AnimationDriver::FrameClock);
        self.set_slow_tick(driver == AnimationDriver::SlowTick);
        // The icon shows on the tab's focused pane while a shader runs there (the tab's own
        // rule, whatever the window's activity); re-render when it or the focus changes.
        let widget = self.obj();
        let tab_focused = widget
            .ancestor(crate::tab::TabWidget::static_type())
            .and_downcast::<crate::tab::TabWidget>()
            .is_some_and(|tab| tab.terminal_for(tab.focused_pane()).as_ref() == Some(&*widget));
        // Focus only matters while a shader runs: an unshaded pane never resyncs the badges.
        let icon = (running && tab_focused, running && vis.has_focus);
        if self.frame.shader_icon.replace(icon) != icon {
            crate::notifications::resync_default();
        }
    }

    /// The animation mode of the pane's profile; Off without one.
    fn animation_mode(&self) -> ShaderAnimation {
        self.frame
            .shader
            .borrow()
            .as_ref()
            .map_or(ShaderAnimation::Off, |s| s.animation)
    }

    /// After a frame drawn at `frame_us` with `stack` (None: unshaded) that stamped `births`.
    /// A born declared cause moves the settle deadline later and (re)arms its timer. A final
    /// settle frame drawn before its deadline (the timer fired early, the frame clock lags)
    /// settles again until that deadline, so no effect stays drawn short of its end. When
    /// settling starts, the animation is re-decided from an idle, since this runs inside the
    /// frame.
    fn note_births(&self, births: CauseSet, frame: Option<(i64, &[StackEntry])>) {
        #[cfg(test)]
        self.frame
            .births_seen
            .set(self.frame.births_seen.get().union(births));
        let final_due = self.frame.settle_final.take();
        let Some((frame_us, stack)) = frame else {
            return;
        };
        let short = final_due.filter(|deadline| frame_us < *deadline);
        if births == CauseSet::default() && short.is_none() {
            return;
        }
        let spec = self.settle_spec(stack);
        let current = self.frame.settle.get();
        let next = crate::shaders::settle_for_frame(
            self.visibility_sample(),
            self.animation_mode(),
            births,
            &spec,
            frame_us,
            current.max(short),
        );
        if next == current {
            return;
        }
        let Some(deadline) = next else {
            self.end_settle();
            return;
        };
        self.frame.settle.set(Some(deadline));
        self.arm_settle_timer(deadline);
        if current.is_none() {
            let weak = self.obj().downgrade();
            glib::idle_add_local_once(move || {
                if let Some(widget) = weak.upgrade() {
                    widget.imp().update_animation();
                }
            });
        }
    }

    /// The settle spec of the running `stack`, read from the registry only when the stack
    /// differs from the one last read for.
    fn settle_spec(&self, stack: &[StackEntry]) -> SettleSpec {
        let mut cached = self.frame.settle_spec.borrow_mut();
        match cached.as_ref() {
            Some((read_for, spec)) if read_for.as_slice() == stack => *spec,
            _ => {
                let spec = crate::shaders::registry().settle_spec(&self.obj());
                *cached = Some((stack.to_vec(), spec));
                spec
            }
        }
    }

    /// (Re)arms the one settle timer to fire at `deadline` (frame-clock µs, the same clock as
    /// `glib::monotonic_time`). A timer armed for a deadline under a millisecond earlier
    /// stays (`settle_rearm`).
    fn arm_settle_timer(&self, deadline: i64) {
        let armed = self.frame.settle_timer.borrow().as_ref().map(|(_, at)| *at);
        if !crate::shaders::settle_rearm(armed, deadline) {
            return;
        }
        if let Some((id, _)) = self.frame.settle_timer.take() {
            id.remove();
        }
        // Whole milliseconds, rounded up: glib truncates a timeout to them, which would fire
        // it before the deadline.
        let wait = u64::try_from(deadline.saturating_sub(glib::monotonic_time())).unwrap_or(0);
        let wait = Duration::from_millis(wait.div_ceil(1_000));
        let weak = self.obj().downgrade();
        let id = glib::timeout_add_local_once(wait, move || {
            if let Some(widget) = weak.upgrade() {
                let imp = widget.imp();
                // Fired: forget the id, a finished source is never removed.
                imp.frame.settle_timer.take();
                imp.settle_reached();
            }
        });
        *self.frame.settle_timer.borrow_mut() = Some((id, deadline));
    }

    /// The settle deadline passed. Settling ends and one final frame is asked for, so each
    /// effect is drawn at its end. That frame is ordinary: births of a declared cause start a
    /// new deadline, and one drawn before the deadline settles again. Otherwise the animation
    /// re-decided here stops the slow tick.
    pub(in crate::terminal_widget) fn settle_reached(&self) {
        let deadline = self.frame.settle.get();
        self.end_settle();
        self.frame.settle_final.set(deadline);
        self.obj().wake_shader_frame();
        self.update_animation();
    }

    /// Ends settling: no deadline, no timer, no final frame awaited.
    fn end_settle(&self) {
        self.frame.settle.set(None);
        self.frame.settle_final.set(None);
        if let Some((id, _)) = self.frame.settle_timer.take() {
            id.remove();
        }
    }

    /// Animates a still pane for `BURST` after a wake event: (re)starts the end timer, then
    /// re-decides the animation, which a running burst steps on the frame clock or slow tick.
    fn start_burst(&self) {
        if let Some(id) = self.frame.burst.take() {
            id.remove();
        }
        let weak = self.obj().downgrade();
        let id = glib::timeout_add_local_once(crate::shaders::BURST, move || {
            if let Some(widget) = weak.upgrade() {
                let imp = widget.imp();
                // Fired: forget the id, a finished source is never removed.
                imp.frame.burst.take();
                imp.update_animation();
            }
        });
        *self.frame.burst.borrow_mut() = Some(id);
        self.update_animation();
    }

    /// At least one shader of the pane's stack runs (linked, not skipped).
    fn shader_running(&self) -> bool {
        crate::shaders::registry().pane_running(&self.obj())
    }

    /// Installs or removes the surface tick that steps the animation every frame.
    fn set_frame_tick(&self, on: bool) {
        if !on {
            if let Some(id) = self.frame.anim_tick.take() {
                id.remove();
            }
            return;
        }
        if self.frame.anim_tick.borrow().is_some() {
            return;
        }
        let Some(surface) = self.surface.borrow().clone() else {
            return;
        };
        let weak = self.obj().downgrade();
        let id = surface.add_tick_callback(move |_, _| {
            if let Some(widget) = weak.upgrade() {
                widget.advance_animation();
            }
            glib::ControlFlow::Continue
        });
        *self.frame.anim_tick.borrow_mut() = Some(id);
    }

    /// Registers the pane on its current window's slow tick, or takes it off the window that
    /// had it (a root change re-registers on the new window).
    fn set_slow_tick(&self, on: bool) {
        let window = if on { self.pacing_window() } else { None };
        let previous = self
            .frame
            .paced_by
            .borrow()
            .as_ref()
            .and_then(glib::WeakRef::upgrade);
        if previous == window {
            return;
        }
        let widget = self.obj();
        if let Some(previous) = &previous {
            previous.pacer_set_animating(&widget, false);
        }
        if let Some(window) = &window {
            window.pacer_set_animating(&widget, true);
        }
        *self.frame.paced_by.borrow_mut() = window.map(|w| w.downgrade());
    }

    /// The shader half of this frame: `Some` only while a shader of the pane runs. Pane time
    /// runs from the pane's first drawn frame on any path, on the frame clock; the inputs are
    /// read at the same instant. `generation`: the snapshot this frame draws, which tells
    /// the viewport moves it shows.
    fn shader_frame(&self, surface: &PaneSurface, generation: u64) -> Option<ShaderFrame> {
        let now = surface
            .frame_clock()
            .map_or_else(glib::monotonic_time, |clock| clock.frame_time());
        let origin = match self.frame.first_frame_us.get() {
            Some(origin) => origin,
            None => {
                self.frame.first_frame_us.set(Some(now));
                now
            }
        };
        let widget = self.obj();
        let stack = crate::shaders::registry().stack_for_frame(&widget);
        if stack.is_empty() {
            return None;
        }
        Some(ShaderFrame {
            stack,
            anim_seq: self.frame.anim_seq.get(),
            frame_time: Duration::from_micros(u64::try_from(now - origin).unwrap_or(0)),
            now_us: now,
            inputs: widget.pane_inputs(now),
            age: self.frame_age_inputs(now, generation),
        })
    }

    /// Dispose: stops the animation, the burst and the settle timer, and leaves the registry,
    /// so the pane's slots give up their programs.
    pub(super) fn forget_shader(&self) {
        self.set_frame_tick(false);
        self.set_slow_tick(false);
        if let Some(id) = self.frame.burst.take() {
            id.remove();
        }
        self.end_settle();
        if self.frame.shader.take().is_some() {
            crate::shaders::registry().detach(&self.obj());
        }
    }

    /// Frees the snapshot's rows and images (pane hidden); the next refresh, on reveal,
    /// captures every row under a blocking lock. A held pane keeps its rows: the reveal draws
    /// the last drawn frame without a capture.
    pub(in crate::terminal_widget) fn release_snapshot(&self) {
        let held = self
            .shared
            .borrow()
            .as_ref()
            .is_some_and(|shared| shared.hold().held());
        if held {
            return;
        }
        self.frame.snapshot.borrow_mut().release_memory();
        self.frame.snapshot_usable.set(false);
        self.frame.drawn.set(false);
    }

    /// Brings the snapshot up to date for a frame: the render mutex is taken inside the
    /// terminal lock and kept after it is released, so rows are copied while the terminal is
    /// free. Main thread.
    ///
    /// The lock is taken as the pane's `DrawLockPolicy` says: a try-lock of `DRAW_LOCK_BUDGET`,
    /// or a blocking one after a skip or without a usable kept snapshot. On a timeout the kept
    /// snapshot stays (`Skipped`), the hold's deadline timer is left alone and the next frame is
    /// asked for from an idle. A synchronized-output hold older than `HOLD_TIMEOUT` is ended
    /// first; while one stays active the copy is the frame frozen at hold begin (`Held`).
    pub(in crate::terminal_widget) fn refresh_snapshot(&self) -> Refresh {
        let mode = self
            .frame
            .lock_policy
            .get()
            .mode(self.frame.snapshot_usable.get());
        self.refresh_in(mode, LockSite::Draw, false)
    }

    /// `refresh_snapshot` with a blocking lock whatever the policy: the frame a selection
    /// gesture needs to resolve its next cell against, right after the view moved.
    pub(in crate::terminal_widget) fn refresh_snapshot_blocking(&self) -> Refresh {
        self.refresh_in(LockMode::Block, LockSite::Selection, false)
    }

    /// One refresh: the hold's plan first (no lock while a young hold stays), then a capture
    /// under the lock in `mode`. `site` tags its bench wait, and only a `LockSite::Draw`
    /// refresh counts as a draw's lock attempt; `user` is an action that ends a hold at once.
    fn refresh_in(&self, mode: LockMode, site: LockSite, user: bool) -> Refresh {
        #[cfg(test)]
        self.frame.refreshes.set(self.frame.refreshes.get() + 1);
        let Some(shared) = self.shared.borrow().clone() else {
            self.record_lock_use(None, Refresh::NotRead, site);
            return Refresh::NotRead;
        };
        let held_since = shared.hold().held_since();
        let plan = hold::refresh_plan(
            held_since,
            Instant::now(),
            user,
            self.frame.drawn.get(),
            self.size_changed(),
        );
        if plan == RefreshPlan::ReuseFrame {
            // No lock, no capture: the frame drawn last stays; overlays are redrawn over it.
            self.track_hold_deadline(true, held_since);
            self.record_lock_use(None, Refresh::Held, site);
            return Refresh::Held;
        }
        #[cfg(feature = "bench")]
        self.bench.borrow_mut().note_snapshot();
        #[cfg(feature = "bench")]
        let started = Instant::now();
        let end_hold = (plan == RefreshPlan::EndHoldThenCapture)
            .then_some(held_since)
            .flatten();
        let mut view = self.frame.snapshot.borrow_mut();
        let attempt = shared.capture_frame(
            site,
            mode,
            view.frame_mut(),
            self.window_rows(),
            end_hold,
            self.now_ms(),
            |t| {
                // The selection follows moved text, or is dropped, in the same hold.
                let synced = self.sync_selection(t.engine_mut());
                matches!(
                    synced,
                    Some(Synced::Moved | Synced::Clamped | Synced::Cleared)
                )
            },
        );
        #[cfg(feature = "bench")]
        if site == LockSite::Draw {
            crate::bench::record_draw_hold(started.elapsed());
        }
        let refresh = match attempt {
            TryLock::Done(Ok(got)) if got.kept => Refresh::NotRead,
            TryLock::Done(Ok(got)) => {
                view.finish(&got.report);
                self.frame.snapshot_usable.set(true);
                self.frame.drawn.set(true);
                self.frame.last_size.set((
                    u16::try_from(view.rows()).unwrap_or(u16::MAX),
                    u16::try_from(view.cols()).unwrap_or(u16::MAX),
                ));
                Refresh::Copied(got.fed)
            }
            TryLock::Done(Err(e)) => {
                log::warn!("pane {:?}: capture refused: {e:?}", self.pane_number.get());
                Refresh::NotRead
            }
            TryLock::TimedOut => Refresh::Skipped,
            TryLock::Refused => Refresh::NotRead,
        };
        // The matches are placed on the rows just captured; a held frame keeps its own.
        if let Refresh::Copied(fed) = refresh {
            let cells = self.search_cells_for(view.frame(), fed);
            view.set_search(cells);
            self.follow_marks();
        } else if matches!(refresh, Refresh::NotRead)
            && self.search.open.get()
            && self.frame.snapshot_usable.get()
            && view.search().is_none()
        {
            // The rows did not change, but the matches may have arrived since the last capture:
            // a kept frame with no highlights asks again.
            let fed = shared.bytes_fed();
            if let Some(cells) = self.search_cells_for(view.frame(), fed) {
                view.set_search(Some(cells));
                self.follow_marks();
            }
        }
        if self.frame.snapshot_usable.get() {
            let span = self.selection_span(view.frame());
            view.set_selection(span);
        }
        let copied = matches!(refresh, Refresh::Copied(_));
        let background = copied.then(|| view.colors().bg);
        let retry = copied && view.needs_retry();
        // A held frame keeps its own list; only a fresh capture can start animations.
        let kitty_stamp = copied.then(|| (view.kitty().screen, view.kitty_generation()));
        drop(view);
        // A selection the sync dropped needs one more frame to disappear.
        if self.sel.cleared_by_sync.replace(false) {
            self.queue_draw();
        }
        if let Some(background) = background {
            self.note_terminal_background(background);
        }
        self.consider_animation_kick(kitty_stamp);
        self.record_lock_use(Some(mode), refresh, site);
        if refresh == Refresh::Skipped {
            self.drop_stale_hold_deadline(held_since);
            self.request_after_skip(skip_follow_up(held_since, Instant::now()));
        } else {
            self.track_hold_deadline(false, held_since);
            if retry {
                self.request_after_skip(SkipFollowUp::Routed);
            }
        }
        refresh
    }

    /// The window's rows in cells: what a frame following the live grid is asked to show.
    fn window_rows(&self) -> u16 {
        self.frame
            .grid
            .get()
            .map_or(super::INITIAL_ROWS as u16, |grid| grid.pty_cells().1)
    }

    /// Milliseconds since this pane first captured: the clock frame capture and the Kitty
    /// animation share.
    fn now_ms(&self) -> u64 {
        let origin = *self.frame.clock.get_or_init(Instant::now);
        u64::try_from(origin.elapsed().as_millis()).unwrap_or(u64::MAX)
    }

    /// The allocation's grid differs from the size of the last capture, so a held frame
    /// no longer fits.
    fn size_changed(&self) -> bool {
        self.frame.grid.get().is_some_and(|grid| {
            let (cols, rows) = grid.pty_cells();
            (rows, cols) != self.frame.last_size.get()
        })
    }

    /// A copied snapshot's default background (a program's OSC 11, its reset, a scheme change)
    /// that differs from the last one read has the tab re-push the pane background and the
    /// header gradient, from an idle: this runs inside a draw, where the tab may be borrowed.
    fn note_terminal_background(&self, rgb: tililix_engine::parser::Rgb) {
        let rgb = tililix_core::HexColor {
            r: rgb.r,
            g: rgb.g,
            b: rgb.b,
        };
        if self.base_colors.borrow().is_none()
            || self.terminal_background.replace(Some(rgb)) == Some(rgb)
        {
            return;
        }
        let weak = self.obj().downgrade();
        glib::idle_add_local_once(move || {
            let Some(tab) = weak.upgrade().and_then(|widget| {
                widget
                    .ancestor(crate::tab::TabWidget::static_type())
                    .and_downcast::<crate::tab::TabWidget>()
            }) else {
                return;
            };
            tab.repaint_pane_tints();
            tab.refresh_window_chrome();
        });
    }

    /// Runs `resize` under the terminal lock and, when it succeeds, begins a capture in the
    /// same hold, so the next draw has a snapshot of the new size even if its try-lock times
    /// out. A resize ends a mode-2026 hold. A hidden pane only resizes: its snapshot stays
    /// released and unusable, so the reveal draw blocks and captures the new grid. `None` when
    /// the lock was refused; the kept snapshot then no longer counts as usable. Main thread;
    /// never from the frame func.
    pub(in crate::terminal_widget) fn resize_terminal_and_copy<E>(
        &self,
        resize: impl FnOnce(&mut Term) -> Result<(), E>,
    ) -> Option<Result<(), E>> {
        let visible = self.is_visible();
        let shared = self.shared.borrow().clone()?;
        let window_rows = self.window_rows();
        let now_ms = self.now_ms();
        let mut view = self.frame.snapshot.borrow_mut();
        let Some((resized, pending)) = shared.with_terminal(LockSite::Other, |t| {
            let resized = resize(t);
            let pending = match (&resized, visible) {
                (Ok(()), true) => {
                    let request = match t.engine().view_top() {
                        ViewTop::At(anchor) => ViewRequest::at(anchor, window_rows),
                        ViewTop::Follow => ViewRequest::follow(window_rows),
                    };
                    Some(
                        view.frame_mut()
                            .begin(t.engine_mut().frame_inputs(now_ms), request),
                    )
                }
                _ => None,
            };
            (resized, pending)
        }) else {
            self.frame.snapshot_usable.set(false);
            #[cfg(test)]
            self.frame.lock_uses.borrow_mut().push("resize-refused");
            return None;
        };
        let pending = pending.map(|begun| begun.map(Pending::complete));
        match pending {
            Some(Ok(report)) => {
                view.finish(&report);
                self.frame.snapshot_usable.set(true);
                self.frame.drawn.set(true);
                self.frame.last_size.set((
                    u16::try_from(view.rows()).unwrap_or(u16::MAX),
                    u16::try_from(view.cols()).unwrap_or(u16::MAX),
                ));
                #[cfg(test)]
                self.frame.lock_uses.borrow_mut().push("resize-copy");
            }
            Some(Err(e)) => {
                log::warn!(
                    "pane {:?}: resize capture refused: {e:?}",
                    self.pane_number.get()
                );
                self.frame.snapshot_usable.set(false);
            }
            // Resized but hidden: nothing of the new size to fall back on.
            None if resized.is_ok() => {
                self.frame.snapshot_usable.set(false);
                #[cfg(test)]
                if !visible {
                    self.frame.lock_uses.borrow_mut().push("resize-hidden");
                }
            }
            None => {}
        }
        Some(resized)
    }

    /// Feeds what one refresh did with the lock to the pane's policy, the test log and, for a
    /// draw (`site` is `LockSite::Draw`), the bench's draw-lock counts.
    fn record_lock_use(&self, mode: Option<LockMode>, refresh: Refresh, site: LockSite) {
        debug_assert!(
            refresh != Refresh::Skipped || matches!(mode, Some(LockMode::Try(_))),
            "only a try-locked refresh can skip"
        );
        let mut policy = self.frame.lock_policy.get();
        policy.record(match refresh {
            Refresh::Copied(_) | Refresh::Held => LockOutcome::Acquired,
            Refresh::Skipped => LockOutcome::TimedOut,
            Refresh::NotRead => LockOutcome::NotAttempted,
        });
        self.frame.lock_policy.set(policy);
        #[cfg(not(feature = "bench"))]
        let _ = site;
        #[cfg(feature = "bench")]
        if let (Some(mode), false, LockSite::Draw) = (mode, refresh == Refresh::NotRead, site) {
            crate::bench::record_draw_lock(
                self.pane_number.get(),
                mode == LockMode::Block,
                refresh == Refresh::Skipped,
            );
        }
        #[cfg(test)]
        self.frame
            .lock_uses
            .borrow_mut()
            .push(lock_use_label(mode, refresh));
    }

    /// After a skipped draw: asks for the next frame from an idle at default priority (a
    /// `queue_draw` from inside `snapshot()` may be dropped by GTK). `Direct` queues the draw
    /// itself; `Routed` goes through `request_output_draw`, like new output.
    fn request_after_skip(&self, follow_up: SkipFollowUp) {
        #[cfg(test)]
        self.frame.lock_uses.borrow_mut().push(match follow_up {
            SkipFollowUp::Routed => "follow-up:routed",
            SkipFollowUp::Direct => "follow-up:direct",
        });
        let weak = self.obj().downgrade();
        glib::idle_add_local_full(glib::Priority::DEFAULT, move || {
            if let Some(widget) = weak.upgrade() {
                match follow_up {
                    SkipFollowUp::Direct => widget.imp().queue_draw(),
                    SkipFollowUp::Routed => widget.imp().request_output_draw(),
                }
            }
            glib::ControlFlow::Break
        });
    }

    /// New output of this pane wants a frame. Hidden: nothing (the reveal
    /// draws). In a Tililix window its pacer decides: focused panes draw now,
    /// unfocused ones at most 30 times a second on one shared slow tick.
    /// Elsewhere: drawn now.
    pub(in crate::terminal_widget) fn request_output_draw(&self) {
        if !self.is_visible() {
            return;
        }
        let Some(window) = self.pacing_window() else {
            self.queue_draw();
            return;
        };
        let route = window.route_output(&self.obj());
        #[cfg(feature = "bench")]
        crate::bench::record_pacing(
            self.pane_number.get(),
            match route {
                Route::DrawNow => crate::bench::PacingEvent::Now,
                Route::Deferred => crate::bench::PacingEvent::Deferred,
            },
        );
        if route == Route::DrawNow {
            self.queue_draw();
        }
    }

    /// A paint that holds output fed after the first unanswered input (its
    /// echo) ends the window's echo wait. Runs inside `snapshot()`: no draw
    /// is queued.
    fn note_echo_painted(&self, fed: u64) {
        if self.frame.echo_fed.get().is_some_and(|at| fed > at) {
            self.frame.echo_fed.set(None);
            if let Some(window) = self.pacing_window() {
                window.pacer_echo_painted(&self.obj());
            }
        }
    }

    /// The user scrolls the viewport or starts a selection: ends the program's hold now, so
    /// what they act on is live, and redraws.
    pub(super) fn end_hold_for_interaction(&self) {
        let held = self
            .shared
            .borrow()
            .as_ref()
            .is_some_and(|shared| shared.hold().held());
        if held {
            self.refresh_in(LockMode::Block, LockSite::Other, true);
            self.queue_draw();
        }
    }

    /// When the active hold began, if one is active and younger than `HOLD_TIMEOUT`. Reads
    /// the hold mirror, so it never takes the terminal lock.
    pub(in crate::terminal_widget) fn young_hold(&self) -> Option<Instant> {
        let since = self.shared.borrow().as_ref()?.hold().held_since()?;
        (hold::decide(Some(since), Instant::now(), false) == HoldDecision::Keep).then_some(since)
    }

    /// While refreshes are held, keeps one one-shot timer that asks for a draw
    /// (through the pacer when unfocused) at the hold's deadline, so a program
    /// that holds and then goes quiet is not frozen past `HOLD_TIMEOUT`; the
    /// check itself stays in the refresh. Removed as soon as a refresh is no
    /// longer held, and re-armed when the hold started again since it was
    /// armed.
    pub(in crate::terminal_widget) fn track_hold_deadline(
        &self,
        held: bool,
        since: Option<Instant>,
    ) {
        let since = match (held, since) {
            (true, Some(since)) => since,
            _ => {
                self.drop_stale_hold_deadline(None);
                return;
            }
        };
        self.drop_stale_hold_deadline(Some(since));
        if self.frame.hold_deadline.borrow().is_some() {
            return;
        }
        let wait = HOLD_TIMEOUT.saturating_sub(since.elapsed()) + Duration::from_millis(1);
        let weak = self.obj().downgrade();
        let id = glib::timeout_add_local_once(wait, move || {
            if let Some(widget) = weak.upgrade() {
                let imp = widget.imp();
                imp.frame.hold_deadline.take();
                imp.request_output_draw();
            }
        });
        *self.frame.hold_deadline.borrow_mut() = Some((id, since));
    }

    /// Removes the deadline timer unless it was armed for the hold that started at `since`
    /// (`None`: no hold is active), so a previous hold's timer never fires into the next one.
    fn drop_stale_hold_deadline(&self, since: Option<Instant>) {
        let stale = self
            .frame
            .hold_deadline
            .borrow()
            .as_ref()
            .is_some_and(|(_, armed)| Some(*armed) != since);
        if stale {
            if let Some((id, _)) = self.frame.hold_deadline.take() {
                id.remove();
            }
        }
    }

    /// The frame last copied; hit-testing reads it so what is selected is what is drawn.
    pub(in crate::terminal_widget) fn snapshot(&self) -> Ref<'_, Snapshot> {
        self.frame.snapshot.borrow()
    }
}

impl crate::terminal_widget::TerminalWidget {
    /// The pane's shader input track. Borrow it for plain reads and writes only: no GTK call
    /// while it is borrowed.
    pub(crate) fn shader_track(&self) -> &RefCell<crate::shader_inputs::PaneTrack> {
        &self.imp().frame.shader_inputs
    }

    /// A wake event for shaders (key, bell, click, title…): nothing for a hidden pane or one
    /// without a running shader, one frame under animation Off, a `BURST` of animation for a
    /// visible pane that does not animate already.
    pub(crate) fn wake_shaders(&self) {
        let imp = self.imp();
        let running = imp.shader_running();
        let mode = imp
            .frame
            .shader
            .borrow()
            .as_ref()
            .map_or(ShaderAnimation::Off, |s| s.animation);
        match crate::shaders::wake_action(running, imp.visibility_sample(), mode) {
            WakeAction::Nothing => {}
            WakeAction::OneFrame => self.wake_shader_frame(),
            WakeAction::Burst => {
                imp.start_burst();
                self.wake_shader_frame();
            }
        }
    }

    /// One shader frame: when a shader of the pane runs, moves `anim_seq` and asks for a draw
    /// through the pane's output pacing (an unfocused pane waits for its window's slow tick).
    /// A pane without a running shader draws nothing and takes no lock.
    pub(crate) fn wake_shader_frame(&self) {
        let imp = self.imp();
        if !imp.shader_running() {
            return;
        }
        imp.frame
            .anim_seq
            .set(imp.frame.anim_seq.get().wrapping_add(1));
        #[cfg(test)]
        imp.frame
            .shader_wake_draws
            .set(imp.frame.shader_wake_draws.get() + 1);
        imp.request_output_draw();
    }

    /// The animation step the next frame carries. Test-only.
    #[cfg(test)]
    pub(crate) fn anim_seq_for_test(&self) -> u64 {
        self.imp().frame.anim_seq.get()
    }

    /// Draws shader wakes asked for so far. Test-only.
    #[cfg(test)]
    pub(crate) fn shader_wake_draws_for_test(&self) -> u64 {
        self.imp().frame.shader_wake_draws.get()
    }

    /// The pane surface's last geometry; `None` before the surface exists.
    pub(crate) fn surface_geometry(&self) -> Option<SurfaceGeometry> {
        self.imp()
            .surface
            .borrow()
            .as_ref()
            .map(PaneSurface::geometry)
    }
}

#[cfg(test)]
impl super::TerminalWidget {
    /// (surface tick installed, registered on a window's slow tick) of the shader animation.
    pub(in crate::terminal_widget) fn animation_state(&self) -> (bool, bool) {
        (
            self.frame.anim_tick.borrow().is_some(),
            self.frame.paced_by.borrow().is_some(),
        )
    }

    /// A wake event's burst of animation is still running.
    pub(in crate::terminal_widget) fn burst_running(&self) -> bool {
        self.frame.burst.borrow().is_some()
    }

    /// (settle deadline, its timer armed).
    pub(in crate::terminal_widget) fn settle_state(&self) -> (Option<i64>, bool) {
        (
            self.frame.settle.get(),
            self.frame.settle_timer.borrow().is_some(),
        )
    }

    /// Every cause presented since the last call.
    pub(in crate::terminal_widget) fn take_births_seen(&self) -> CauseSet {
        self.frame.births_seen.take()
    }

    /// Snapshot refreshes so far.
    pub(in crate::terminal_widget) fn refresh_count(&self) -> u64 {
        self.frame.refreshes.get()
    }

    /// Each snapshot row's text, without trailing blanks; empty once released.
    pub(in crate::terminal_widget) fn snapshot_text(&self) -> Vec<String> {
        let snap = self.frame.snapshot.borrow();
        (0..snap.rows())
            .map(|r| {
                let line: String = snap.screen().row(r).iter().map(|c| c.c).collect();
                line.trim_end_matches([' ', '\0']).to_owned()
            })
            .collect()
    }

    /// Whether the program's synchronized-output hold is active.
    pub(in crate::terminal_widget) fn hold_active_for_test(&self) -> bool {
        self.shared
            .borrow()
            .as_ref()
            .is_some_and(|shared| shared.hold().held())
    }

    /// Queues a draw whatever the visibility (callers normally gate on it).
    pub(in crate::terminal_widget) fn queue_draw_for_test(&self) {
        self.queue_draw();
    }

    /// Another thread takes this pane's terminal lock and returns once it holds it. It lets go
    /// once a waiter has stayed blocked on the lock for 100 ms (a try-lock gives up after
    /// 500 µs, so only a blocking draw counts), or after 10 s as a safety cap.
    pub(in crate::terminal_widget) fn hold_lock_elsewhere_for_test(&self) -> LockHolder {
        let shared = self.shared.borrow().clone().expect("the terminal exists");
        let released = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&released);
        let (locked_tx, locked_rx) = std::sync::mpsc::channel();
        let thread = std::thread::spawn(move || {
            let guard = shared.lock().expect("the terminal lock");
            locked_tx.send(()).expect("the test waits");
            let started = Instant::now();
            let mut blocked_since = None;
            while started.elapsed() < Duration::from_secs(10) {
                if shared.demand() > 0 {
                    let since = *blocked_since.get_or_insert_with(Instant::now);
                    if since.elapsed() >= Duration::from_millis(100) {
                        break;
                    }
                } else {
                    blocked_since = None;
                }
                std::thread::sleep(Duration::from_millis(2));
            }
            flag.store(true, Ordering::Release);
            drop(guard);
        });
        locked_rx.recv().expect("the holder locked the terminal");
        LockHolder {
            released,
            thread: Some(thread),
        }
    }
}

/// Another thread holding a pane's terminal lock until a draw blocks on it (tests); joined on drop.
#[cfg(test)]
pub(in crate::terminal_widget) struct LockHolder {
    released: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

#[cfg(test)]
impl LockHolder {
    /// Set just before the other thread unlocks, so a draw that got the lock afterwards sees it.
    pub(in crate::terminal_widget) fn released(&self) -> bool {
        self.released.load(Ordering::Acquire)
    }
}

#[cfg(test)]
impl Drop for LockHolder {
    fn drop(&mut self) {
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

#[cfg(test)]
mod frame_params_tests {
    use super::*;
    use tililix_render::types::{CursorStyle, FeatureSetId};
    fn snapshot_after(bytes: &[u8]) -> Snapshot {
        crate::presenter::test_support::snapshot_of(bytes)
    }

    fn inputs() -> FrameInputs {
        FrameInputs {
            geometry: SurfaceGeometry {
                size_px: (800, 600),
                scale: 1.25,
                top_inset_px: 43,
            },
            feature_set: FeatureSetId(7),
            ligatures: true,
            focused: true,
            card_focused: false,
            blink_on: true,
            selection: (0.4, 0.6, 1.0, 0.3),
            hovered_url: vec![(1, 2, 5)],
            unfocused: (0.2, 0.1),
            background: None,
            opacity: 0.92,
            shader: None,
            preedit: None,
        }
    }

    #[test]
    fn card_focus_keeps_the_focused_look_with_a_hollow_cursor() {
        let mut i = inputs();
        i.focused = false;
        i.card_focused = true;
        let p = frame_params(&snapshot_after(b"\x1b[1 q"), &i);
        assert!(p.focused, "the pane keeps its focused look");
        assert_eq!(p.unfocused.transparency, 0.0);
        assert_eq!(p.unfocused.desaturation, 0.0);
        assert_eq!(
            p.cursor_style,
            CursorStyle::Hollow,
            "the keys are in the card"
        );
        i.blink_on = false;
        assert!(
            frame_params(&snapshot_after(b"\x1b[1 q"), &i).cursor_visible,
            "no blink"
        );
    }

    #[test]
    fn frames_carry_ghostty_s_search_colours() {
        let p = frame_params(&snapshot_after(b""), &inputs());
        assert_eq!(
            p.search_colors,
            tililix_render::types::SearchColors::default()
        );
        assert_eq!(p.search_colors.selected_bg, [0xF2, 0xA5, 0x7E]);
    }

    #[test]
    fn geometry_font_url_and_selection_pass_through() {
        let p = frame_params(&snapshot_after(b""), &inputs());
        assert_eq!((p.size_px, p.scale, p.top_inset_px), ((800, 600), 1.25, 43));
        assert_eq!(p.feature_set, FeatureSetId(7));
        assert!(p.ligatures);
        assert_eq!(p.hovered_url, [(1, 2, 5)]);
        assert_eq!(
            p.selection_color,
            SrgbAlpha {
                rgb: [102, 153, 255],
                alpha: 0.3
            }
        );
    }

    #[test]
    fn before_the_first_push_the_background_is_the_snapshot_s_at_the_global_opacity() {
        let snap = snapshot_after(b"");
        let bg = snap.colors().bg;
        assert_eq!(
            frame_params(&snap, &inputs()).background,
            SrgbAlpha {
                rgb: [bg.r, bg.g, bg.b],
                alpha: 0.92
            }
        );
    }

    #[test]
    fn the_pushed_background_wins() {
        let mut i = inputs();
        i.background = Some(PaneBackground {
            rgb: tililix_core::HexColor { r: 1, g: 2, b: 3 },
            alpha: 0.5,
        });
        assert_eq!(
            frame_params(&snapshot_after(b""), &i).background,
            SrgbAlpha {
                rgb: [1, 2, 3],
                alpha: 0.5
            }
        );
    }

    #[test]
    fn an_unfocused_pane_gets_a_hollow_cursor_and_the_effects() {
        let mut i = inputs();
        i.focused = false;
        let p = frame_params(&snapshot_after(b""), &i);
        assert!(!p.focused);
        assert_eq!(p.cursor_style, CursorStyle::Hollow);
        assert_eq!(
            p.unfocused,
            UnfocusedEffects {
                transparency: 0.2,
                desaturation: 0.1
            }
        );
    }

    #[test]
    fn a_focused_pane_gets_no_effects_and_the_decscusr_shape() {
        let p = frame_params(&snapshot_after(b"\x1b[6 q"), &inputs());
        assert_eq!(p.cursor_style, CursorStyle::Bar);
        assert_eq!(p.unfocused, UnfocusedEffects::default());
    }

    #[test]
    fn a_blinking_cursor_hides_in_its_off_phase_only_when_focused() {
        let snap = snapshot_after(b"\x1b[5 q");
        let mut i = inputs();
        i.blink_on = false;
        assert!(!frame_params(&snap, &i).cursor_visible);
        i.focused = false;
        assert!(
            frame_params(&snap, &i).cursor_visible,
            "an unfocused cursor does not blink"
        );
    }

    #[test]
    fn dectcem_off_hides_the_cursor() {
        assert!(!frame_params(&snapshot_after(b"\x1b[?25l"), &inputs()).cursor_visible);
    }
}

#[cfg(test)]
mod skip_follow_up_tests {
    use super::*;

    #[test]
    fn skip_follow_up_without_a_hold_is_routed() {
        assert_eq!(skip_follow_up(None, Instant::now()), SkipFollowUp::Routed);
    }

    #[test]
    fn skip_follow_up_before_the_deadline_is_routed() {
        let since = Instant::now();
        assert_eq!(
            skip_follow_up(Some(since), since + HOLD_TIMEOUT - Duration::from_millis(1)),
            SkipFollowUp::Routed
        );
    }

    /// The skipped draw was the one meant to end the hold: its retry must not wait for pacing.
    #[test]
    fn skip_follow_up_at_the_deadline_draws_directly() {
        let since = Instant::now();
        assert_eq!(
            skip_follow_up(Some(since), since + HOLD_TIMEOUT),
            SkipFollowUp::Direct
        );
    }
}
