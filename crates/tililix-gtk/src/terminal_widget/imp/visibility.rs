//! Pane visibility: what is on screen, sampled from GTK and judged by
//! `tililix_term::visibility`. A hidden pane (unmapped, or its toplevel
//! suspended or minimized) still parses and applies events, but it does
//! not copy its snapshot, render or blink, and its surface keeps only its
//! last texture. Unfocused is not hidden.

use std::cell::{Cell, RefCell};

use glib::subclass::prelude::*;
use gtk4::prelude::*;
use tililix_term::visibility::{transition, BlinkChange, PaneVisibility};

/// The pane's last visibility sample and the window it listens to.
/// `mapped` is recorded by the map/unmap handlers rather than read from
/// `is_mapped()`, so the order in which GTK runs its own class handler
/// cannot matter. Invariant: `toplevel` holds handlers on exactly the
/// pane's current root window, or none.
#[derive(Default)]
pub(in crate::terminal_widget) struct VisibilityState {
    state: Cell<PaneVisibility>,
    mapped: Cell<bool>,
    toplevel: RefCell<Option<(glib::WeakRef<gtk4::Window>, Vec<glib::SignalHandlerId>)>>,
    #[cfg(test)]
    forced: Cell<(Option<bool>, Option<bool>)>,
    #[cfg(test)]
    toplevel_notifications: Cell<u32>,
}

impl super::TerminalWidget {
    /// True while the pane is on screen (main thread). Callers gate draws and
    /// echo redraws on it; parsing and event application never are.
    pub(in crate::terminal_widget) fn is_visible(&self) -> bool {
        self.vis.state.get().visible()
    }

    /// The last sample, as the shader animation reads it.
    pub(super) fn visibility_sample(&self) -> PaneVisibility {
        self.vis.state.get()
    }

    /// Connects map/unmap and root changes; called once from `constructed`.
    pub(super) fn install_visibility_tracking(&self) {
        let widget = self.obj();
        widget.connect_map(|w| {
            w.imp().vis.mapped.set(true);
            // Mapping allocates the pane a few times: no size hint for those.
            w.imp()
                .size_hint
                .borrow_mut()
                .on_mapped(std::time::Instant::now());
            w.imp().refresh_visibility();
        });
        widget.connect_unmap(|w| {
            w.imp().vis.mapped.set(false);
            w.imp().refresh_visibility();
        });
        widget.connect_root_notify(|w| w.imp().rewire_toplevel());
    }

    /// Moves the toplevel handlers to the current root window: the old
    /// window's pacer forgets the pane and its handlers are disconnected (DnD,
    /// tear-off), then `notify::suspended` and `notify::is-active` are
    /// connected and the pane resampled and redrawn; an open search is poked
    /// in its new window.
    fn rewire_toplevel(&self) {
        if let Some((old, ids)) = self.vis.toplevel.take() {
            if let Some(old) = old.upgrade() {
                // Moved, torn off or closed: the old window's pacer lets go.
                if let Some(old) = old.downcast_ref::<crate::window::Window>() {
                    old.pacer_forget(&self.obj());
                }
                for id in ids {
                    old.disconnect(id);
                }
            }
        }
        if let Some(window) = self.obj().root().and_downcast::<gtk4::Window>() {
            let weak = self.obj().downgrade();
            let on_change = move |_: &gtk4::Window| {
                if let Some(widget) = weak.upgrade() {
                    let imp = widget.imp();
                    #[cfg(test)]
                    imp.vis
                        .toplevel_notifications
                        .set(imp.vis.toplevel_notifications.get() + 1);
                    imp.refresh_visibility();
                }
            };
            let ids = vec![
                window.connect_suspended_notify(on_change.clone()),
                window.connect_is_active_notify(on_change),
            ];
            *self.vis.toplevel.borrow_mut() = Some((window.downgrade(), ids));
        }
        // A moved pane's maintainer may have missed output while the pane was
        // between windows.
        self.search_poke();
        self.refresh_visibility();
        // Output the old window still held back draws here.
        if self.is_visible() {
            self.queue_draw();
        }
        // A window learns of a pane's shader failures when the pane first shows in it.
        if self.frame.shader.borrow().is_some() {
            crate::shaders::registry().notify_pane_window(&self.obj());
        }
    }

    /// Whether the last sample allows a blink timer (focused, active window, visible).
    pub(super) fn pane_blinks(&self) -> bool {
        self.vis.state.get().blinks()
    }

    /// Resamples, then acts on the edges: hide → free the snapshot and the
    /// surface's GL targets, stop the animation timer, leave the window's pacer;
    /// reveal → arm a 0 ms animation timer, render visible again, draw (a full copy, a full rebuild) and poke the search maintainer;
    /// focus gain → leave the
    /// pacer and draw now; focus loss → end its echo wait; either focus edge
    /// → tell the program (DECSET 1004); blink edges → start/stop the timer.
    pub(super) fn refresh_visibility(&self) {
        let next = self.sample_visibility();
        let prev = self.vis.state.replace(next);
        let change = transition(prev, next);
        if next.visible() != prev.visible() {
            self.search_set_visible(next.visible());
        }
        if change.hidden {
            self.stop_animation_timer();
            self.release_snapshot();
            self.set_surface_visible(false);
            self.pacer_forget();
        }
        if change.revealed {
            // Playback resumes at once; the first tick advances at most one frame.
            self.arm_animation_timer(std::time::Duration::ZERO);
            self.set_surface_visible(true);
            self.queue_draw();
            // A hidden pane's maintainer spaced its pokes out: catch up.
            self.search_poke();
        }
        if next.focused() && !prev.focused() {
            // It has the keyboard: drawn at once, never paced.
            self.pacer_forget();
            self.queue_draw();
            self.report_focus(true);
        } else if prev.focused() && !next.focused() {
            self.end_echo_wait();
            self.report_focus(false);
        }
        match change.blink {
            BlinkChange::Start => self.start_cursor_blink(),
            BlinkChange::Stop => self.stop_cursor_blink(),
            BlinkChange::None => {}
        }
        // Every sample may start or stop the shader animation (hide, reveal, focus, backdrop,
        // minimise, a new root window).
        self.update_animation();
    }

    /// Takes the pane out of its window's pacer (nothing outside a Tililix
    /// window).
    fn pacer_forget(&self) {
        if let Some(window) = self.pacing_window() {
            window.pacer_forget(&self.obj());
        }
    }

    /// The pane lost the keyboard: its echo no longer holds back its window's
    /// slow tick, which now paints its output.
    fn end_echo_wait(&self) {
        self.frame.echo_fed.set(None);
        if let Some(window) = self.pacing_window() {
            window.pacer_echo_painted(&self.obj());
        }
    }

    /// Reads mapping, focus and the root window's state now.
    fn sample_visibility(&self) -> PaneVisibility {
        let window = self.obj().root().and_downcast::<gtk4::Window>();
        let sampled = PaneVisibility {
            mapped: self.vis.mapped.get(),
            toplevel_suspended: window.as_ref().is_some_and(|w| w.is_suspended()),
            toplevel_minimized: window.as_ref().is_some_and(toplevel_minimized),
            has_focus: self.focus.has_focus.get(),
            window_active: window.as_ref().is_some_and(|w| w.is_active()),
        };
        #[cfg(test)]
        let sampled = self.with_forced_toplevel(sampled);
        sampled
    }
}

impl super::TerminalWidget {
    /// Receives the keystrokes now: keyboard focus inside the active window.
    pub(in crate::terminal_widget) fn is_focused_pane(&self) -> bool {
        self.vis.state.get().focused()
    }

    /// The Tililix window whose pacer routes this pane's draws; `None` outside
    /// one (a bare window draws directly).
    pub(in crate::terminal_widget) fn pacing_window(&self) -> Option<crate::window::Window> {
        self.obj()
            .root()
            .and_then(|root| root.dynamic_cast::<crate::window::Window>().ok())
    }
}

impl crate::terminal_widget::TerminalWidget {
    /// Whether this pane receives the keystrokes now (keyboard focus inside
    /// the active window); its output is never paced then.
    pub(crate) fn is_focused_pane(&self) -> bool {
        self.imp().is_focused_pane()
    }
}

/// X11 sets MINIMIZED together with SUSPENDED (so `notify::suspended`
/// covers it); Wayland reports only SUSPENDED. Read on each sample.
///
/// X11 reports neither for a window on another workspace or one fully covered
/// (GDK exposes the window's own `_NET_WM_DESKTOP`, but no current desktop and
/// no notification when it changes), and window managers that never set
/// `_NET_WM_STATE_HIDDEN` on minimise (i3) never pause: those panes keep
/// rendering, which costs CPU and GPU only.
fn toplevel_minimized(window: &gtk4::Window) -> bool {
    window
        .surface()
        .and_downcast::<gtk4::gdk::Toplevel>()
        .is_some_and(|t| t.state().contains(gtk4::gdk::ToplevelState::MINIMIZED))
}

#[cfg(test)]
impl super::TerminalWidget {
    /// Overrides what the window reports (`None` = real): Xvfb has no window
    /// manager, so no window is ever active or suspended there. Resamples.
    pub(in crate::terminal_widget) fn force_toplevel_for_test(
        &self,
        active: Option<bool>,
        suspended: Option<bool>,
    ) {
        self.vis.forced.set((active, suspended));
        self.refresh_visibility();
    }

    /// Runs the root-change handler without moving the pane.
    pub(in crate::terminal_widget) fn rewire_toplevel_for_test(&self) {
        self.rewire_toplevel();
    }

    /// The window whose state this pane listens to.
    pub(in crate::terminal_widget) fn wired_toplevel(&self) -> Option<gtk4::Window> {
        self.vis
            .toplevel
            .borrow()
            .as_ref()
            .and_then(|(w, _)| w.upgrade())
    }

    /// How many toplevel notifications reached this pane.
    pub(in crate::terminal_widget) fn toplevel_notifications(&self) -> u32 {
        self.vis.toplevel_notifications.get()
    }

    /// The sample with the forced window state applied.
    fn with_forced_toplevel(&self, mut v: PaneVisibility) -> PaneVisibility {
        let (active, suspended) = self.vis.forced.get();
        v.window_active = active.unwrap_or(v.window_active);
        v.toplevel_suspended = suspended.unwrap_or(v.toplevel_suspended);
        v
    }
}
