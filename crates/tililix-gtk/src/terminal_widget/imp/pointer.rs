//! Mouse wheel, buttons and motion: reports to programs that track the
//! mouse, otherwise viewport scrolling, selection and URL opening.

use glib::subclass::prelude::*;
use gtk4::prelude::*;
use tililix_core::bench::LockSite;

use crate::shader_inputs::ShaderEvent;

/// Number of lines to scroll per mouse wheel tick.
const SCROLL_LINES: f64 = 3.0;

/// URL schemes that are safe to open via `xdg-open`.
///
/// Only web URLs are allowed — `file://` is excluded because `xdg-open`
/// can execute `.desktop` files and scripts, and `ftp://` is deprecated.
const SAFE_SCHEMES: &[&str] = &["http://", "https://"];

/// What a wheel event did, decided under the terminal lock.
enum ScrollOutcome {
    /// No font or encoder yet: let GTK propagate the event.
    Proceed,
    /// The viewport moved.
    Scrolled,
    /// The program tracks the mouse: write these bytes to the PTY.
    Write(Vec<u8>),
    /// The program tracks the mouse but the pointer is over the inset strip,
    /// which maps to no cell: report nothing and stop the event.
    Dropped,
}

impl super::TerminalWidget {
    /// Encode and send a mouse button event to the PTY, in device px from the grid origin.
    ///
    /// Returns `true` if mouse tracking is active and the event was
    /// forwarded, `false` otherwise (caller should handle normally). A press
    /// over the inset strip maps to no cell: it is consumed and not reported,
    /// and so is that button's next release, so the program never sees any
    /// half of a click the user made on the header.
    pub(in crate::terminal_widget) fn forward_mouse_button(
        &self,
        gdk_button: u32,
        action: i32,
        x: f64,
        y: f64,
        modifier: gdk4::ModifierType,
    ) -> bool {
        let geometry = self.hit_geometry();
        let forwarded = self
            .with_terminal(LockSite::Key, |t| {
                if !t.is_mouse_tracking() {
                    return None;
                }
                let geometry = geometry?;
                let bit = 1u32.checked_shl(gdk_button).unwrap_or(0);
                let swallowed = self.swallowed_presses.get();
                if action == tililix_vt::ffi::GHOSTTY_MOUSE_ACTION_PRESS {
                    if geometry.cell_at(x, y).is_none() {
                        self.swallowed_presses.set(swallowed | bit);
                        return Some(None);
                    }
                    self.swallowed_presses.set(swallowed & !bit);
                } else if action == tililix_vt::ffi::GHOSTTY_MOUSE_ACTION_RELEASE
                    && swallowed & bit != 0
                {
                    self.swallowed_presses.set(swallowed & !bit);
                    return Some(None);
                }
                let mut input_ref = self.input.borrow_mut();
                let input = input_ref.as_mut()?;
                Some(input.encode_mouse_button(
                    gdk_button,
                    action,
                    geometry.encoder_point(x, y),
                    modifier,
                    t,
                    geometry.grid_area_px(),
                    geometry.cell_px,
                ))
            })
            .flatten();
        let Some(bytes) = forwarded else {
            return false;
        };
        if let Some(bytes) = bytes {
            self.send_pty_bytes(bytes);
        }
        true
    }

    /// Encode and send a mouse motion event to the PTY.
    ///
    /// Returns `true` if bytes were produced and sent.
    fn forward_mouse_motion(&self, x: f64, y: f64, modifier: gdk4::ModifierType) -> bool {
        let geometry = self.hit_geometry();
        let forwarded = self
            .with_terminal(LockSite::Key, |t| {
                if !t.is_mouse_tracking() {
                    return None;
                }
                let geometry = geometry?;
                let mut input_ref = self.input.borrow_mut();
                let input = input_ref.as_mut()?;
                Some(input.encode_mouse_motion(
                    geometry.encoder_point(x, y),
                    modifier,
                    t,
                    geometry.grid_area_px(),
                    geometry.cell_px,
                ))
            })
            .flatten();
        let Some(bytes) = forwarded else {
            return false;
        };
        if let Some(bytes) = bytes {
            self.send_pty_bytes(bytes);
        }
        true
    }

    /// One wheel step `dy` at logical `position`: scrolls the viewport, or
    /// reports the wheel to a program tracking the mouse. Over the inset strip
    /// a tracking program gets nothing.
    pub(in crate::terminal_widget) fn on_wheel(
        &self,
        dy: f64,
        position: (f64, f64),
        modifier: gdk4::ModifierType,
    ) -> glib::Propagation {
        let geometry = self.hit_geometry();
        let outcome = self.with_terminal(LockSite::Key, |t| {
            if !t.is_mouse_tracking() {
                t.scroll_viewport_delta((dy * SCROLL_LINES) as isize);
                return ScrollOutcome::Scrolled;
            }
            let Some(geometry) = geometry else {
                return ScrollOutcome::Proceed;
            };
            if geometry.cell_at(position.0, position.1).is_none() {
                return ScrollOutcome::Dropped;
            }
            let mut input_ref = self.input.borrow_mut();
            let Some(input) = input_ref.as_mut() else {
                return ScrollOutcome::Proceed;
            };
            match input.encode_scroll(
                dy,
                geometry.encoder_point(position.0, position.1),
                modifier,
                t,
                true,
                geometry.grid_area_px(),
                geometry.cell_px,
            ) {
                crate::input::ScrollAction::WriteBytes(bytes) => ScrollOutcome::Write(bytes),
                crate::input::ScrollAction::ScrollViewport(delta) => {
                    t.scroll_viewport_delta(delta);
                    ScrollOutcome::Scrolled
                }
            }
        });
        match outcome {
            None | Some(ScrollOutcome::Proceed) => return glib::Propagation::Proceed,
            Some(ScrollOutcome::Write(bytes)) => self.send_pty_bytes(bytes),
            // The user moved the viewport: show them live content. Wheel
            // events sent to the program leave its hold alone.
            Some(ScrollOutcome::Scrolled) => {
                self.end_hold_for_interaction();
                self.obj().note_shader_event(ShaderEvent::Scroll);
            }
            Some(ScrollOutcome::Dropped) => return glib::Propagation::Stop,
        }

        self.sync_adjustment_from_terminal();
        self.queue_draw();
        glib::Propagation::Stop
    }

    /// Attaches the wheel, click and motion controllers.
    pub(super) fn install_pointer_controllers(&self) {
        let widget = self.obj();
        // --- Scroll (vertical, discrete only) ---
        // DISCRETE ensures one event per wheel click (dy = ±1) instead
        // of a stream of smooth-scroll fractions.
        let scroll_controller = gtk4::EventControllerScroll::new(
            gtk4::EventControllerScrollFlags::VERTICAL | gtk4::EventControllerScrollFlags::DISCRETE,
        );
        let weak_widget = widget.downgrade();
        scroll_controller.connect_scroll(move |ctrl, _dx, dy| {
            let Some(widget) = weak_widget.upgrade() else {
                return glib::Propagation::Proceed;
            };
            let imp = widget.imp();

            let position = imp.last_mouse_pos.get();
            let modifier = ctrl
                .current_event()
                .map(|ev| ev.modifier_state())
                .unwrap_or(gdk4::ModifierType::empty());
            imp.on_wheel(dy, position, modifier)
        });
        widget.add_controller(scroll_controller);

        // --- Mouse click (double/triple-click selection, Ctrl+Click URL open,
        //     right-click context menu) ---
        let click_gesture = gtk4::GestureClick::new();
        click_gesture.set_button(0);
        let weak_widget = widget.downgrade();
        click_gesture.connect_pressed(move |gesture, n_press, x, y| {
            let Some(widget) = weak_widget.upgrade() else {
                return;
            };
            let imp = widget.imp();

            let modifier = gesture
                .current_event()
                .map(|ev| ev.modifier_state())
                .unwrap_or(gdk4::ModifierType::empty());
            let gdk_button = gesture.current_button();
            widget.note_pointer_press(gdk_button, x, y);

            // A click on an unfocused pane focuses it first, as Ghostty
            // does: a program tracking the mouse would otherwise consume
            // it. The focusing primary click goes no further — no report,
            // no selection — while other buttons focus and still act.
            // Every press decides the swallow afresh: a cancelled sequence
            // (grab broken) ends without `released`, and its stale flag
            // must not eat the release of the next, legitimate click.
            let focusing_primary = !widget.has_focus() && gdk_button == gdk4::BUTTON_PRIMARY;
            imp.suppress_primary_release.set(focusing_primary);
            if !widget.has_focus() {
                widget.grab_focus();
                if focusing_primary {
                    return;
                }
            }

            if imp.forward_mouse_button(
                gdk_button,
                tililix_vt::ffi::GHOSTTY_MOUSE_ACTION_PRESS,
                x,
                y,
                modifier,
            ) {
                return;
            }

            // Right-click when the program is NOT tracking the mouse:
            // emit a signal so the tab can show the context popover.
            if gdk_button == gdk4::BUTTON_SECONDARY {
                widget.emit_by_name::<()>("context-menu-requested", &[&x, &y]);
                return;
            }

            if gdk_button != gdk4::BUTTON_PRIMARY {
                return;
            }

            let Some(pos) = imp.pixel_to_grid(x, y) else {
                return;
            };

            // Ctrl+Click opens URL — don't start selection.
            if n_press == 1 && modifier.contains(gdk4::ModifierType::CONTROL_MASK) {
                let hovered = imp.sel.hovered_url.borrow();
                if let Some(hovered) = hovered.as_ref() {
                    let url = &hovered.url;
                    let scheme_ok = SAFE_SCHEMES
                        .iter()
                        .any(|s| url.to_lowercase().starts_with(s));
                    if scheme_ok {
                        log::info!("opening URL: {url}");
                        if let Err(e) = crate::launcher_env::xdg_open(url.as_ref()) {
                            log::warn!("failed to open URL with xdg-open: {e}");
                        }
                    } else {
                        log::warn!("refusing to open URL with disallowed scheme: {url}");
                    }
                }
                return;
            }

            let shift = modifier.contains(gdk4::ModifierType::SHIFT_MASK);
            imp.begin_selection(pos, n_press, shift);
        });

        // --- Mouse button release (forwarded when mouse tracking is active) ---
        let weak_widget = widget.downgrade();
        click_gesture.connect_released(move |gesture, _n_press, x, y| {
            let Some(widget) = weak_widget.upgrade() else {
                return;
            };
            let imp = widget.imp();
            let modifier = gesture
                .current_event()
                .map(|ev| ev.modifier_state())
                .unwrap_or(gdk4::ModifierType::empty());
            let gdk_button = gesture.current_button();
            widget.note_pointer_release(gdk_button);

            if gdk_button == gdk4::BUTTON_PRIMARY && imp.suppress_primary_release.replace(false) {
                return;
            }

            imp.forward_mouse_button(
                gdk_button,
                tililix_vt::ffi::GHOSTTY_MOUSE_ACTION_RELEASE,
                x,
                y,
                modifier,
            );

            // Stop selection tracking and auto-scroll. Release never clears selection.
            imp.sel.is_selecting.set(false);
            imp.stop_selection_scroll();
        });
        // A cancelled sequence ends without `released`: the shader mouse must not stay held.
        let weak_widget = widget.downgrade();
        click_gesture.connect_cancel(move |_, _| {
            if let Some(widget) = weak_widget.upgrade() {
                widget.note_pointer_cancel();
            }
        });
        widget.add_controller(click_gesture);

        // --- Mouse motion (URL hover + selection drag) ---
        let motion_controller = gtk4::EventControllerMotion::new();
        let weak_widget = widget.downgrade();
        motion_controller.connect_motion(move |ctrl, x, y| {
            let Some(widget) = weak_widget.upgrade() else {
                return;
            };
            let imp = widget.imp();
            imp.last_mouse_pos.set((x, y));
            widget.note_pointer_motion(x, y);

            // Forward motion to PTY when mouse tracking is active.
            let modifier = ctrl
                .current_event()
                .map(|ev| ev.modifier_state())
                .unwrap_or(gdk4::ModifierType::empty());
            if imp.forward_mouse_motion(x, y, modifier) {
                return;
            }

            // Extend selection while the primary button is held; above or
            // below the grid (the inset strip counts as above) it auto-scrolls.
            if imp.sel.is_selecting.get() {
                if let Some(geometry) = imp.hit_geometry() {
                    let (top, bottom) = geometry.grid_span_logical();
                    let cell_height = geometry.cell_height_logical();
                    if y < top {
                        let distance = ((top - y) / cell_height).max(1.0) as usize;
                        imp.start_selection_scroll(-1, distance);
                        // Also extend selection to the edge immediately.
                        let granularity = imp.sel.selection_granularity.get();
                        let vp = imp.viewport_offset();
                        let (rows, cols) = imp
                            .with_terminal(LockSite::Selection, |t| (t.rows(), t.cols()))
                            .unwrap_or((0, 0));
                        imp.extend_selection_to_edge(-1, granularity, vp, rows, cols);
                        imp.queue_draw();
                    } else if y > bottom {
                        let distance = ((y - bottom) / cell_height).max(1.0) as usize;
                        imp.start_selection_scroll(1, distance);
                        let granularity = imp.sel.selection_granularity.get();
                        let vp = imp.viewport_offset();
                        let (rows, cols) = imp
                            .with_terminal(LockSite::Selection, |t| (t.rows(), t.cols()))
                            .unwrap_or((0, 0));
                        imp.extend_selection_to_edge(1, granularity, vp, rows, cols);
                        imp.queue_draw();
                    } else {
                        imp.stop_selection_scroll();
                        if let Some((row, col)) = imp.pixel_to_grid(x, y) {
                            imp.extend_selection_to(row, col);
                        }
                    }
                }
            }

            imp.update_hovered_url(x, y);
        });
        widget.add_controller(motion_controller);
    }
}
