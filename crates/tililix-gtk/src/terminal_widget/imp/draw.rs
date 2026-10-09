//! The pane's GL surface: its frame func (snapshot refresh, `FrameParams`),
//! the bench frame hooks, and the synchronized-output hold.

use glib::subclass::prelude::*;
use gtk4::prelude::*;
use std::cell::{Cell, Ref, RefCell};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tililix_core::bench::LockSite;
use tililix_core::PaneBackground;
use tililix_render::types::{FeatureSetId, FrameParams, SrgbAlpha, UnfocusedEffects};
use tililix_term::hold::{self, HoldDecision, HOLD_TIMEOUT};
use tililix_vt::hold::HoldState;
use tililix_vt::snapshot::{BeginOutcome, CursorShape, RenderHandle, Snapshot};

use super::controllers::GridSize;
use crate::pane_surface::{PaneSurface, SurfaceGeometry};
use crate::presenter::{InlinePresenter, Presenter};

/// Per-pane drawing state: the snapshot the surface draws, the terminal's
/// render handle, and the font and grid the surface was last sized with.
#[derive(Default)]
pub(in crate::terminal_widget) struct FrameState {
    /// Main-thread copy of the terminal frame; drawn and hit-tested with no lock held.
    pub(in crate::terminal_widget) snapshot: RefCell<Snapshot>,
    /// Fetched once from the terminal; locked after it (order terminal → render).
    pub(in crate::terminal_widget) render: RefCell<Option<RenderHandle>>,
    /// Feed count of the snapshot the last draw painted; the wake callback
    /// queues a draw only when more output was fed since. Only a draw that
    /// copied the terminal updates it: a hidden or held draw leaves it, so
    /// the output it did not show still gets its frame.
    pub(in crate::terminal_widget) painted_fed: Cell<u64>,
    /// The terminal's synchronized-output flags, fetched once.
    pub(in crate::terminal_widget) hold: RefCell<Option<Arc<HoldState>>>,
    /// One-shot timer that queues a draw at the active hold's deadline.
    pub(in crate::terminal_widget) hold_deadline: RefCell<Option<glib::SourceId>>,
    /// An idle that syncs the scrollbar and pointer from the snapshot is queued.
    pub(in crate::terminal_widget) chrome_sync_queued: Cell<bool>,
    /// The font the presenter last accepted; `None` until one was.
    pub(in crate::terminal_widget) font: Cell<Option<AppliedFont>>,
    /// The grid the terminal and the PTY were last resized to.
    pub(in crate::terminal_widget) grid: Cell<Option<GridSize>>,
    /// The fallback colour last handed to the surface.
    pub(in crate::terminal_widget) fallback: Cell<Option<SrgbAlpha>>,
    /// Snapshot refreshes so far (tests count copies with it).
    #[cfg(test)]
    pub(in crate::terminal_widget) refreshes: Cell<u64>,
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

/// The widget-owned half of a frame, gathered before the snapshot is read.
#[derive(Debug, Clone, PartialEq)]
pub(in crate::terminal_widget) struct FrameInputs {
    pub(in crate::terminal_widget) geometry: SurfaceGeometry,
    /// Interned by the presenter for the applied font and switches.
    pub(in crate::terminal_widget) feature_set: FeatureSetId,
    pub(in crate::terminal_widget) ligatures: bool,
    pub(in crate::terminal_widget) focused: bool,
    /// False during the off half of a blinking cursor.
    pub(in crate::terminal_widget) blink_on: bool,
    /// RGBA in `0..=1`, as `set_selection_color` stores it.
    pub(in crate::terminal_widget) selection: (f64, f64, f64, f64),
    pub(in crate::terminal_widget) hovered_url: Option<(usize, usize, usize)>,
    /// Unfocused (transparency, desaturation) from the appearance config.
    pub(in crate::terminal_widget) unfocused: (f64, f64),
    /// The pushed pane background; `None` before the first push.
    pub(in crate::terminal_widget) background: Option<PaneBackground>,
    /// Global `background_opacity`; read only for the fallback background.
    pub(in crate::terminal_widget) opacity: f64,
}

/// The frame's params. The default background is always filled: the pushed
/// value, else the snapshot's default background at the global opacity, so a
/// pane drawn before the tab pushed its colour never shows stale defaults.
pub(in crate::terminal_widget) fn frame_params(
    snap: &Snapshot,
    inputs: &FrameInputs,
) -> FrameParams {
    use tililix_render::types::CursorStyle;
    let focused = inputs.focused;
    let cursor = snap.cursor();
    let background = inputs.background.unwrap_or_else(|| {
        let bg = snap.colors().background;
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
            .is_some_and(|c| c.visible && (!focused || !c.blinking || inputs.blink_on)),
        cursor_style: if focused {
            cursor.map_or(CursorStyle::Block, |c| frame_cursor_style(c.shape))
        } else {
            CursorStyle::Hollow
        },
        selection_color: srgb_alpha(inputs.selection),
        hovered_url: inputs.hovered_url,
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
    }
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

/// The configured `background_opacity`; core's default outside an application.
fn global_background_opacity() -> f64 {
    gio::Application::default()
        .and_then(|app| app.downcast::<crate::application::Application>().ok())
        .map_or(
            tililix_core::AppearanceConfig::default().background_opacity,
            |app| app.config().appearance.background_opacity,
        )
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
        if let Some(fed) = self.refresh_snapshot() {
            self.frame.painted_fed.set(fed);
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
        let params = frame_params(&snap, &inputs);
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
            blink_on: self.focus.cursor_blink_visible.get(),
            selection: self.selection_color.get(),
            hovered_url: self
                .sel
                .hovered_url
                .borrow()
                .as_ref()
                .map(|h| (h.row, h.start_col, h.end_col)),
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

    /// Frees the snapshot's grid and image cache (pane hidden); the next
    /// refresh, on reveal, copies every row.
    pub(super) fn release_snapshot(&self) {
        self.frame.snapshot.borrow_mut().release_memory();
    }

    /// Brings the snapshot up to date: the render mutex is taken inside the
    /// terminal lock and kept after it is released, so rows are copied while
    /// the terminal is free. Then, with no
    /// lock held, it stores the widget's selection for the renderer. Main thread.
    ///
    /// A synchronized-output hold older than `HOLD_TIMEOUT` is ended first;
    /// while one stays active the copy is the frame frozen at hold begin.
    ///
    /// Returns the feed count the copy holds (`TerminalShared::fed_count`,
    /// read under the same lock), or `None` when the terminal was not read:
    /// nothing copied, or a held frame, which shows none of the newer output.
    pub(super) fn refresh_snapshot(&self) -> Option<u64> {
        #[cfg(test)]
        self.frame.refreshes.set(self.frame.refreshes.get() + 1);
        if self.frame.render.borrow().is_none() {
            let handle = self.with_terminal(LockSite::Draw, |t| t.render_handle());
            *self.frame.render.borrow_mut() = handle;
        }
        let render = self.frame.render.borrow().clone()?;
        let hold = self.hold_state();
        let shared = self.shared.borrow().clone();
        let mut snap = self.frame.snapshot.borrow_mut();
        let copied = self.with_terminal(LockSite::Draw, |t| {
            #[cfg(feature = "bench")]
            self.bench.borrow_mut().note_snapshot();
            let fed = shared.as_ref().map_or(0, |s| s.fed_count());
            let mut guard = render.lock();
            if let Some(hold) = &hold {
                if hold::decide(hold.held_since(), Instant::now(), false) == HoldDecision::End {
                    // OPT_MODE invokes no callback, so holding render here is safe.
                    t.end_render_hold();
                }
            }
            let outcome = t.begin_snapshot(&mut guard, &mut snap);
            (guard, fed, outcome)
        });
        let copied = copied.map(|(mut guard, fed, outcome)| {
            guard.finish_snapshot(&mut snap);
            (fed, outcome)
        });
        snap.set_selection(
            self.sel
                .selection_start
                .borrow()
                .zip(*self.sel.selection_end.borrow()),
        );
        drop(snap);
        let held = matches!(copied, Some((_, BeginOutcome::Held)));
        self.track_hold_deadline(held, hold.as_ref().and_then(|h| h.held_since()));
        match copied {
            Some((fed, BeginOutcome::Updated)) => Some(fed),
            _ => None,
        }
    }

    /// The user scrolls the viewport or starts a selection: ends the
    /// program's hold now, so what they act on is live, and redraws.
    pub(super) fn end_hold_for_interaction(&self) {
        let Some(hold) = self.hold_state() else {
            return;
        };
        if hold::decide(hold.held_since(), Instant::now(), true) == HoldDecision::End {
            self.with_terminal(LockSite::Other, |t| t.end_render_hold());
            self.queue_draw();
        }
    }

    /// The terminal's hold flags, fetched once (one lock) and kept.
    fn hold_state(&self) -> Option<Arc<HoldState>> {
        if let Some(hold) = self.frame.hold.borrow().as_ref() {
            return Some(Arc::clone(hold));
        }
        let hold = self.with_terminal(LockSite::Other, |t| t.hold_state())?;
        *self.frame.hold.borrow_mut() = Some(Arc::clone(&hold));
        Some(hold)
    }

    /// While refreshes are held, keeps one one-shot timer that queues a draw
    /// at the hold's deadline, so a program that holds and then goes quiet
    /// is not frozen past `HOLD_TIMEOUT`; the check itself stays in the
    /// refresh. Removed as soon as a refresh is no longer held.
    fn track_hold_deadline(&self, held: bool, since: Option<Instant>) {
        let since = match (held, since) {
            (true, Some(since)) => since,
            _ => {
                if let Some(id) = self.frame.hold_deadline.take() {
                    id.remove();
                }
                return;
            }
        };
        if self.frame.hold_deadline.borrow().is_some() {
            return;
        }
        let wait = HOLD_TIMEOUT.saturating_sub(since.elapsed()) + Duration::from_millis(1);
        let weak = self.obj().downgrade();
        let id = glib::timeout_add_local_once(wait, move || {
            if let Some(widget) = weak.upgrade() {
                let imp = widget.imp();
                imp.frame.hold_deadline.take();
                imp.queue_draw();
            }
        });
        *self.frame.hold_deadline.borrow_mut() = Some(id);
    }

    /// The frame last copied; hit-testing reads it so what is selected is what is drawn.
    pub(in crate::terminal_widget) fn snapshot(&self) -> Ref<'_, Snapshot> {
        self.frame.snapshot.borrow()
    }
}

#[cfg(test)]
impl super::TerminalWidget {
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
        self.hold_state().is_some_and(|h| h.held())
    }

    /// Queues a draw whatever the visibility (callers normally gate on it).
    pub(in crate::terminal_widget) fn queue_draw_for_test(&self) {
        self.queue_draw();
    }
}

#[cfg(test)]
mod frame_params_tests {
    use super::*;
    use tililix_render::types::{CursorStyle, FeatureSetId};
    use tililix_vt::Terminal;

    fn snapshot_after(bytes: &[u8]) -> Snapshot {
        let mut terminal = Terminal::new(4, 10, 0).expect("terminal");
        terminal.feed(bytes);
        terminal.snapshot()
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
            blink_on: true,
            selection: (0.4, 0.6, 1.0, 0.3),
            hovered_url: Some((1, 2, 5)),
            unfocused: (0.2, 0.1),
            background: None,
            opacity: 0.92,
        }
    }

    #[test]
    fn geometry_font_url_and_selection_pass_through() {
        let p = frame_params(&snapshot_after(b""), &inputs());
        assert_eq!((p.size_px, p.scale, p.top_inset_px), ((800, 600), 1.25, 43));
        assert_eq!(p.feature_set, FeatureSetId(7));
        assert!(p.ligatures);
        assert_eq!(p.hovered_url, Some((1, 2, 5)));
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
        let bg = snap.colors().background;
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
