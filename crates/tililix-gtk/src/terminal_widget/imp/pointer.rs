//! Mouse wheel, buttons and motion: reports to programs that track the
//! mouse, otherwise viewport scrolling, selection and URL opening.

use glib::subclass::prelude::*;
use gtk4::prelude::*;

/// Number of lines to scroll per mouse wheel tick.
const SCROLL_LINES: f64 = 3.0;

/// URL schemes that are safe to open via `xdg-open`.
///
/// Only web URLs are allowed — `file://` is excluded because `xdg-open`
/// can execute `.desktop` files and scripts, and `ftp://` is deprecated.
const SAFE_SCHEMES: &[&str] = &["http://", "https://"];

impl super::TerminalWidget {
    /// Return `(screen_size, cell_size)` from the renderer and drawing area.
    fn screen_cell_sizes(&self) -> Option<((u32, u32), (u32, u32))> {
        let renderer_ref = self.frame.renderer.borrow();
        let renderer = renderer_ref.as_ref()?;
        let da_ref = self.drawing_area.borrow();
        let da = da_ref.as_ref()?;
        Some((
            (da.width() as u32, da.height() as u32),
            (renderer.cell_width() as u32, renderer.cell_height() as u32),
        ))
    }

    /// Encode and send a mouse button event to the PTY.
    ///
    /// Returns `true` if mouse tracking is active and the event was
    /// forwarded, `false` otherwise (caller should handle normally).
    fn forward_mouse_button(
        &self,
        gdk_button: u32,
        action: i32,
        x: f64,
        y: f64,
        modifier: gdk4::ModifierType,
    ) -> bool {
        let (is_tracking, raw_handle) = {
            let terminal_ref = self.terminal.borrow();
            match terminal_ref.as_ref() {
                Some(t) => (t.is_mouse_tracking(), t.raw_handle()),
                None => return false,
            }
        };
        if !is_tracking {
            return false;
        }

        let Some((screen_size, cell_size)) = self.screen_cell_sizes() else {
            return false;
        };

        let bytes = {
            let mut input_ref = self.input.borrow_mut();
            let Some(input) = input_ref.as_mut() else {
                return false;
            };
            input.encode_mouse_button(
                gdk_button,
                action,
                (x, y),
                modifier,
                raw_handle,
                screen_size,
                cell_size,
            )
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
        let (is_tracking, raw_handle) = {
            let terminal_ref = self.terminal.borrow();
            match terminal_ref.as_ref() {
                Some(t) => (t.is_mouse_tracking(), t.raw_handle()),
                None => return false,
            }
        };
        if !is_tracking {
            return false;
        }

        let Some((screen_size, cell_size)) = self.screen_cell_sizes() else {
            return false;
        };

        let bytes = {
            let mut input_ref = self.input.borrow_mut();
            let Some(input) = input_ref.as_mut() else {
                return false;
            };
            input.encode_mouse_motion((x, y), modifier, raw_handle, screen_size, cell_size)
        };

        if let Some(bytes) = bytes {
            self.send_pty_bytes(bytes);
        }
        true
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

            let (mouse_tracking, raw_handle) = {
                let terminal_ref = imp.terminal.borrow();
                match terminal_ref.as_ref() {
                    Some(t) => (t.is_mouse_tracking(), t.raw_handle()),
                    None => return glib::Propagation::Proceed,
                }
            };

            if mouse_tracking {
                let Some((screen_size, cell_size)) = imp.screen_cell_sizes() else {
                    return glib::Propagation::Proceed;
                };

                let position = imp.last_mouse_pos.get();
                let modifier = ctrl
                    .current_event()
                    .map(|ev| ev.modifier_state())
                    .unwrap_or(gdk4::ModifierType::empty());

                let action = {
                    let mut input_ref = imp.input.borrow_mut();
                    let Some(input) = input_ref.as_mut() else {
                        return glib::Propagation::Proceed;
                    };
                    input.encode_scroll(
                        dy,
                        position,
                        modifier,
                        raw_handle,
                        true,
                        screen_size,
                        cell_size,
                    )
                };

                match action {
                    crate::input::ScrollAction::WriteBytes(bytes) => {
                        imp.send_pty_bytes(bytes);
                    }
                    crate::input::ScrollAction::ScrollViewport(delta) => {
                        if let Some(terminal) = imp.terminal.borrow_mut().as_mut() {
                            terminal.scroll_viewport_delta(delta);
                        }
                    }
                }
            } else {
                let delta = (dy * SCROLL_LINES) as isize;
                if let Some(terminal) = imp.terminal.borrow_mut().as_mut() {
                    terminal.scroll_viewport_delta(delta);
                }
            }

            imp.sync_adjustment_from_terminal();
            imp.queue_draw();
            glib::Propagation::Stop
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
                        match std::process::Command::new("xdg-open").arg(url).spawn() {
                            Ok(_) => {}
                            Err(e) => log::warn!("failed to open URL with xdg-open: {e}"),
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

            // Forward motion to PTY when mouse tracking is active.
            let modifier = ctrl
                .current_event()
                .map(|ev| ev.modifier_state())
                .unwrap_or(gdk4::ModifierType::empty());
            if imp.forward_mouse_motion(x, y, modifier) {
                return;
            }

            // Extend selection while the primary button is held.
            if imp.sel.is_selecting.get() {
                let (widget_height, cell_height) = {
                    let da_ref = imp.drawing_area.borrow();
                    let r = imp.frame.renderer.borrow();
                    (
                        da_ref.as_ref().map(|da| da.height() as f64).unwrap_or(0.0),
                        r.as_ref().map(|r| r.cell_height()).unwrap_or(16.0),
                    )
                };

                if y < 0.0 {
                    let distance = ((-y) / cell_height).max(1.0) as usize;
                    imp.start_selection_scroll(-1, distance);
                    // Also extend selection to the edge immediately.
                    let granularity = imp.sel.selection_granularity.get();
                    let vp = imp.viewport_offset();
                    let (rows, cols) = {
                        let t = imp.terminal.borrow();
                        t.as_ref().map(|t| (t.rows(), t.cols())).unwrap_or((0, 0))
                    };
                    imp.extend_selection_to_edge(-1, granularity, vp, rows, cols);
                    imp.queue_draw();
                } else if y > widget_height {
                    let distance = ((y - widget_height) / cell_height).max(1.0) as usize;
                    imp.start_selection_scroll(1, distance);
                    let granularity = imp.sel.selection_granularity.get();
                    let vp = imp.viewport_offset();
                    let (rows, cols) = {
                        let t = imp.terminal.borrow();
                        t.as_ref().map(|t| (t.rows(), t.cols())).unwrap_or((0, 0))
                    };
                    imp.extend_selection_to_edge(1, granularity, vp, rows, cols);
                    imp.queue_draw();
                } else {
                    imp.stop_selection_scroll();
                    if let Some((row, col)) = imp.pixel_to_grid(x, y) {
                        imp.extend_selection_to(row, col);
                    }
                }
            }

            imp.update_hovered_url(x, y);
        });
        widget.add_controller(motion_controller);
    }
}
