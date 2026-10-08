//! The drawing surface: the inner `DrawingArea`, its draw function and the
//! bench frame hooks.

use glib::subclass::prelude::*;
use gtk4::prelude::*;
use std::cell::{Cell, Ref, RefCell};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tililix_core::bench::LockSite;
use tililix_core::CursorStyle;
use tililix_term::hold::{self, HoldDecision, HOLD_TIMEOUT};
use tililix_vt::hold::HoldState;
use tililix_vt::snapshot::{BeginOutcome, CursorShape, RenderHandle, Snapshot};

use crate::renderer::{RenderParams, TerminalRenderer};

/// Per-pane drawing state: the renderer, the snapshot it draws and the
/// terminal's render handle.
#[derive(Default)]
pub(in crate::terminal_widget) struct FrameState {
    /// The Pango/Cairo renderer (created lazily on first draw).
    pub(in crate::terminal_widget) renderer: RefCell<Option<TerminalRenderer>>,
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
    /// Snapshot refreshes so far (tests count copies with it).
    #[cfg(test)]
    pub(in crate::terminal_widget) refreshes: Cell<u64>,
}

impl super::TerminalWidget {
    /// Creates the inner `DrawingArea`, its bench frame hooks and its draw
    /// function, parents it to the widget and stores it. Called once, from
    /// `constructed`.
    pub(super) fn install_drawing_area(&self) {
        let widget = self.obj();
        // --- Create the inner DrawingArea ---
        let da = gtk4::DrawingArea::new();
        da.set_cursor_from_name(Some("text"));
        da.set_hexpand(true);
        da.set_vexpand(true);
        da.set_parent(&*widget);

        // Bench: log each painted frame at the end of the frame
        // (after-paint), on whichever frame clock the pane is realized with.
        #[cfg(feature = "bench")]
        {
            let weak = widget.downgrade();
            da.connect_realize(move |da| {
                let (Some(widget), Some(clock)) = (weak.upgrade(), da.frame_clock()) else {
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
                widget.imp().bench.borrow_mut().watch_frames(clock, handler);
            });
            let weak = widget.downgrade();
            da.connect_unrealize(move |_| {
                if let Some(widget) = weak.upgrade() {
                    widget.imp().bench.borrow_mut().unwatch_frames();
                }
            });
        }

        // --- Draw function ---
        // We need a weak reference to the widget to access imp fields
        // from inside the draw closure.
        let weak_widget = widget.downgrade();
        da.set_draw_func(move |da, cr, width, height| {
            let Some(widget) = weak_widget.upgrade() else {
                return;
            };
            let imp = widget.imp();
            // Mapped but its toplevel is suspended or minimized: nobody sees
            // this frame, so neither copy nor paint it. Nothing is copied, so
            // `painted_fed` keeps the last painted count and the wake still
            // draws newer output once the pane shows again.
            if !imp.is_visible() {
                return;
            }
            let pango_ctx = da.pango_context();

            // Lazily create the renderer on first draw (needs PangoContext).
            // On first creation, synchronize the terminal grid size with
            // the actual window dimensions — connect_resize fires before
            // the renderer exists and silently skips.
            let mut renderer_ref = imp.frame.renderer.borrow_mut();
            let first_draw = renderer_ref.is_none();
            if first_draw {
                let font_family = imp.config_font_family.borrow();
                let font_size = imp.config_font_size.get();
                let mut renderer = TerminalRenderer::new(&pango_ctx, &font_family, font_size);
                renderer.set_default_colors(
                    imp.config_fg.get(),
                    imp.config_bg.get(),
                    imp.config_cursor_color.get(),
                );
                *renderer_ref = Some(renderer);
                log::debug!("renderer created lazily on first draw");
            }
            let Some(renderer) = renderer_ref.as_mut() else {
                return;
            };

            // The first frame sizes the grid to the real font and area.
            let first_grid = if first_draw {
                imp.with_terminal(LockSite::Draw, |terminal| {
                    // Cell size goes first so the resize below sizes
                    // libghostty's pixel dimensions with the real font.
                    terminal
                        .set_cell_size(renderer.cell_width() as u32, renderer.cell_height() as u32);
                    let (rows, cols) = renderer.grid_size(f64::from(width), f64::from(height));
                    if rows == 0 || cols == 0 {
                        return None;
                    }
                    if let Err(e) = terminal.resize(rows, cols) {
                        log::warn!("first-draw resize to {cols}x{rows} failed: {e}");
                    }
                    Some((rows, cols))
                })
                .flatten()
            } else {
                None
            };
            // The PTY learns the first grid once the terminal is released:
            // resizing it signals the child and needs no terminal access.
            if let Some((rows, cols)) = first_grid {
                if let Some(pty) = imp.io.pty_process.borrow().as_ref() {
                    let _ = pty.resize(cols as u16, rows as u16, width as u16, height as u16);
                }
            }

            if let Some(fed) = imp.refresh_snapshot() {
                imp.frame.painted_fed.set(fed);
                imp.queue_sync_from_snapshot();
            }
            // After the refresh: the frame logs the echo count of the snapshot it paints.
            #[cfg(feature = "bench")]
            if let Some(clock) = da.frame_clock() {
                imp.bench.borrow_mut().on_draw(clock.frame_counter());
            }
            let snap = imp.snapshot();
            let focused = imp.focus.has_focus.get();
            let cursor = snap.cursor();
            let hovered_url = imp
                .sel
                .hovered_url
                .borrow()
                .as_ref()
                .map(|h| (h.row, h.start_col, h.end_col));
            let params = RenderParams {
                cursor_row: cursor.map_or(0, |c| c.row),
                cursor_col: cursor.map_or(0, |c| c.col),
                cursor_visible: cursor.is_some_and(|c| {
                    c.visible && (!focused || !c.blinking || imp.focus.cursor_blink_visible.get())
                }),
                cursor_style: if focused {
                    cursor.map_or(CursorStyle::Block, |c| cursor_style(c.shape))
                } else {
                    CursorStyle::BlockHollow
                },
                width: f64::from(width),
                height: f64::from(height),
                selection_color: imp.selection_color.get(),
                hovered_url,
                viewport_top: snap.viewport().offset,
                text_transparency: if focused {
                    0.0
                } else {
                    imp.config_unfocused_text_transparency.get()
                },
                text_desaturation: if focused {
                    0.0
                } else {
                    imp.config_unfocused_text_desaturation.get()
                },
            };
            renderer.render(cr, &pango_ctx, &snap, &params);
        });

        *self.drawing_area.borrow_mut() = Some(da);
    }

    /// Request a redraw of the inner drawing area.
    pub(super) fn queue_draw(&self) {
        let da_ref = self.drawing_area.borrow();
        if let Some(da) = da_ref.as_ref() {
            da.queue_draw();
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

/// The configured-style enum for a DECSCUSR shape.
fn cursor_style(shape: CursorShape) -> CursorStyle {
    match shape {
        CursorShape::Bar => CursorStyle::Bar,
        CursorShape::Block => CursorStyle::Block,
        CursorShape::Underline => CursorStyle::Underline,
        CursorShape::BlockHollow => CursorStyle::BlockHollow,
    }
}
