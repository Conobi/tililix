//! Mouse wheel, buttons and motion: reports to programs that track the
//! mouse, otherwise viewport scrolling, selection, link opening and the
//! context menu.

use glib::subclass::prelude::*;
use gtk4::prelude::*;
use tililix_core::bench::LockSite;
use tililix_core::selection::drag_started;
use tililix_engine::engine::ViewScroll;
use tililix_engine::input::MouseTracking;
use tililix_term::term::Term;

use crate::shader_inputs::ShaderEvent;

/// Number of lines to scroll per mouse wheel tick.
const SCROLL_LINES: f64 = 3.0;

/// What a wheel event did, decided under the terminal lock.
enum ScrollOutcome {
    /// No font or encoder yet: let GTK propagate the event.
    Proceed,
    /// The viewport scrolls by this many rows (negative toward history).
    Scroll(isize),
    /// The program tracks the mouse: write these bytes to the PTY.
    Write(Vec<u8>),
    /// Alternate scroll turned the wheel into these cursor keys: write them and drop the
    /// selection, as Ghostty does.
    CursorKeys(Vec<u8>),
    /// The program tracks the mouse but the pointer is over the inset strip,
    /// which maps to no cell: report nothing and stop the event.
    Dropped,
}

/// Whether the program asked for mouse reports.
fn mouse_tracking(t: &Term) -> bool {
    t.engine().mouse_modes().tracking != MouseTracking::None
}

/// The engine's view scroll for a wheel or scrollbar step of `rows`, saturated into `i32`.
pub(super) fn lines_scroll(rows: isize) -> ViewScroll {
    ViewScroll::Lines(i32::try_from(rows).unwrap_or(if rows < 0 { i32::MIN } else { i32::MAX }))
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
        action: crate::input::MouseAction,
        x: f64,
        y: f64,
        modifier: gdk4::ModifierType,
    ) -> bool {
        let geometry = self.hit_geometry();
        let forwarded = self
            .with_terminal(LockSite::Key, |t| {
                if !mouse_tracking(t) {
                    if action == crate::input::MouseAction::Release {
                        if let Some(input) = self.input.borrow_mut().as_mut() {
                            input.forget_button(gdk_button);
                        }
                    }
                    return None;
                }
                let geometry = geometry?;
                let bit = 1u32.checked_shl(gdk_button).unwrap_or(0);
                let swallowed = self.swallowed_presses.get();
                if action == crate::input::MouseAction::Press {
                    if geometry.cell_at(x, y).is_none() {
                        self.swallowed_presses.set(swallowed | bit);
                        return Some(None);
                    }
                    self.swallowed_presses.set(swallowed & !bit);
                } else if action == crate::input::MouseAction::Release && swallowed & bit != 0 {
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
                if !mouse_tracking(t) {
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

    /// One wheel step `dy` at logical `position`: scrolls the viewport,
    /// reports the wheel to a program tracking the mouse, or on the alternate
    /// screen (which has no scrollback) sends cursor keys, so pagers scroll,
    /// and drops the selection. Over the inset strip a tracking program gets
    /// nothing. A viewport scroll is a user scroll: bumps the search's
    /// user-scroll epoch.
    pub(in crate::terminal_widget) fn on_wheel(
        &self,
        dy: f64,
        position: (f64, f64),
        modifier: gdk4::ModifierType,
    ) -> glib::Propagation {
        let geometry = self.hit_geometry();
        let outcome = self.with_terminal(LockSite::Key, |t| {
            let lines = (dy * SCROLL_LINES) as isize;
            let alternate_keys = self
                .input
                .borrow_mut()
                .as_mut()
                .and_then(|input| input.alternate_scroll_keys(lines, t));
            if let Some(keys) = alternate_keys {
                return ScrollOutcome::CursorKeys(keys);
            }
            if !mouse_tracking(t) {
                return ScrollOutcome::Scroll(lines);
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
                crate::input::ScrollAction::ScrollViewport(delta) => ScrollOutcome::Scroll(delta),
            }
        });
        match outcome {
            None | Some(ScrollOutcome::Proceed) => return glib::Propagation::Proceed,
            Some(ScrollOutcome::Write(bytes)) => self.send_pty_bytes(bytes),
            Some(ScrollOutcome::CursorKeys(keys)) if keys.is_empty() => {}
            // Ghostty clears only when keys go out, not for a zero-line turn.
            Some(ScrollOutcome::CursorKeys(keys)) => {
                self.release_selection();
                self.send_pty_bytes(keys);
            }
            // The user moved the viewport: show them live content. Wheel
            // events sent to the program leave its hold alone.
            Some(ScrollOutcome::Scroll(rows)) => {
                self.scroll_viewport(lines_scroll(rows));
                self.note_user_scroll();
                self.end_hold_for_interaction();
                self.obj().note_shader_event(ShaderEvent::Scroll);
            }
            Some(ScrollOutcome::Dropped) => return glib::Propagation::Stop,
        }

        self.sync_adjustment_from_terminal();
        self.queue_draw();
        glib::Propagation::Stop
    }

    /// A pointer motion to logical `(x, y)`, as the motion controller reports
    /// it. The hovered link follows the pointer whether or not the program
    /// tracks the mouse (a Ctrl+click opens only the hovered link), its pill
    /// showing at once while Ctrl is held; then the motion is reported to a tracking program, or
    /// extends a selection drag (a char press only once past half a cell or into another row),
    /// auto-scrolling above or below the grid (the inset strip counts as above). A drag motion
    /// without the primary button held ends the drag instead.
    pub(in crate::terminal_widget) fn on_motion(
        &self,
        x: f64,
        y: f64,
        modifier: gdk4::ModifierType,
    ) {
        self.last_mouse_pos.set((x, y));
        self.obj().note_pointer_motion(x, y);
        let ctrl = modifier.contains(gdk4::ModifierType::CONTROL_MASK);
        let was_ctrl = self.sel.hover_ctrl.replace(ctrl);
        self.update_hovered_url(x, y);
        if ctrl && !was_ctrl {
            self.on_ctrl_press();
        }
        if self.forward_mouse_motion(x, y, modifier) || !self.sel.is_selecting.get() {
            return;
        }
        if !modifier.contains(gdk4::ModifierType::BUTTON1_MASK) {
            // The release never came (grab lost): the drag is over.
            self.end_selection_drag();
            return;
        }
        let Some(geometry) = self.hit_geometry() else {
            return;
        };
        if !self.sel.extending.get() {
            let (press_x, press_row) = self.sel.press_at.get();
            let other_row = geometry.cell_at(x, y).map(|cell| cell.0) != Some(press_row);
            let cell_width = f64::from(geometry.cell_px.0) / geometry.scale;
            if !drag_started(x - press_x, other_row, cell_width) {
                return;
            }
            self.sel.extending.set(true);
        }
        let (top, bottom) = geometry.grid_span_logical();
        let direction = if y < top {
            Some((-1, top - y))
        } else if y > bottom {
            Some((1, y - bottom))
        } else {
            None
        };
        match direction {
            Some((direction, past)) => {
                let distance = (past / geometry.cell_height_logical()).max(1.0) as usize;
                self.start_selection_scroll(direction, distance);
                // Also extend the selection to the edge at once.
                let cell = super::selection::edge(self.snapshot().frame(), direction);
                self.extend_in(cell);
            }
            None => {
                self.stop_selection_scroll();
                if let Some(cell) = geometry.cell_at(x, y) {
                    self.extend_in(cell);
                }
            }
        }
        self.queue_draw();
    }

    /// The pointer left the pane: no link is hovered any more.
    pub(in crate::terminal_widget) fn on_leave(&self) {
        self.clear_hovered_url();
    }

    /// A button press at logical `(x, y)`, GTK's click count `n_press`, as the
    /// click gesture reports it.
    ///
    /// Every Ctrl+primary press and every secondary press first look the link
    /// under the pointer up again (blocking lock). A Ctrl+press over a link is
    /// never reported to a program tracking the mouse, nor is its release; an
    /// unfocused pane is focused on the way, a primary single click opens the
    /// link when it is the one the hover showed (otherwise only the hover
    /// refreshes) and a secondary one shows the context menu. Otherwise a
    /// click on an unfocused pane focuses it first, as Ghostty does, and that
    /// primary click goes no further; then a tracking program gets the press,
    /// or a right-click shows the menu, or a primary press selects. A middle click on a pane
    /// that no program tracks focuses it if needed and pastes PRIMARY in the same click.
    pub(in crate::terminal_widget) fn on_press(
        &self,
        gdk_button: u32,
        n_press: i32,
        x: f64,
        y: f64,
        modifier: gdk4::ModifierType,
    ) {
        let widget = self.obj();
        widget.note_pointer_press(gdk_button, x, y);
        let primary = gdk_button == gdk4::BUTTON_PRIMARY;
        let secondary = gdk_button == gdk4::BUTTON_SECONDARY;
        let ctrl = modifier.contains(gdk4::ModifierType::CONTROL_MASK);
        let focused = widget.has_focus();
        let link = if secondary || (primary && ctrl) {
            self.link_at_press(x, y)
        } else {
            None
        };
        // A Ctrl+press on a link is Tililix's: never reported.
        let kept = ctrl && link.is_some();

        // Every press decides the swallow afresh: a cancelled sequence (grab
        // broken) ends without `released`, and its stale flag must not eat
        // the release of the next, legitimate click.
        let focusing_primary = primary && !kept && !focused;
        self.suppress_primary_release
            .set(focusing_primary || (primary && kept));
        if !widget.has_focus() {
            widget.grab_focus();
            if focusing_primary {
                return;
            }
        }

        // The menu offers only the target the hover showed.
        let seen = link.filter(|l| l.hovered);
        if kept {
            if primary {
                if let (1, Some(link)) = (n_press, seen.as_ref()) {
                    self.open_link(link);
                }
            } else {
                self.swallow_release(gdk_button);
                self.show_context_menu(seen, x, y);
            }
            return;
        }

        if self.forward_mouse_button(gdk_button, crate::input::MouseAction::Press, x, y, modifier) {
            return;
        }

        // Right-click when the program is NOT tracking the mouse: the tab
        // shows the context menu.
        if secondary {
            self.show_context_menu(seen, x, y);
            return;
        }

        // Middle click pastes PRIMARY (focusing the pane first, as Ghostty and kitty do), unless
        // GTK's setting is off or a selection drag is under way.
        if gdk_button == gdk4::BUTTON_MIDDLE {
            if !self.sel.is_selecting.get() && widget.settings().is_gtk_enable_primary_paste() {
                self.paste_from_clipboard(&widget, &widget.primary_clipboard());
            }
            return;
        }
        if !primary {
            return;
        }

        let Some(cell) = self.hit_geometry().and_then(|g| g.cell_at(x, y)) else {
            return;
        };

        // A Ctrl+click off any link selects nothing.
        if n_press == 1 && ctrl {
            return;
        }

        let shift = modifier.contains(gdk4::ModifierType::SHIFT_MASK);
        self.sel.press_at.set((x, cell.0));
        self.begin_selection(cell, n_press, shift);
    }

    /// A button release, as the click gesture reports it: swallowed after a primary press that
    /// only focused the pane or was kept on a link, else reported to a program tracking the
    /// mouse (unless its press was swallowed). A primary release ends a selection drag and its
    /// auto-scroll and puts a non-empty selection on PRIMARY (no toast); other buttons leave a
    /// drag alone. It never clears the selection.
    pub(in crate::terminal_widget) fn on_release(
        &self,
        gdk_button: u32,
        x: f64,
        y: f64,
        modifier: gdk4::ModifierType,
    ) {
        self.obj().note_pointer_release(gdk_button);
        if gdk_button == gdk4::BUTTON_PRIMARY && self.suppress_primary_release.replace(false) {
            return;
        }
        self.forward_mouse_button(
            gdk_button,
            crate::input::MouseAction::Release,
            x,
            y,
            modifier,
        );
        if gdk_button != gdk4::BUTTON_PRIMARY || !self.sel.is_selecting.replace(false) {
            return;
        }
        self.stop_selection_scroll();
        let widget = self.obj().clone();
        self.copy_text_then(move |text| widget.primary_clipboard().set_text(&text));
    }

    /// A cancelled sequence (grab broken) ends without `released`: the shader mouse must not
    /// stay held, and a selection drag ends without setting PRIMARY.
    pub(in crate::terminal_widget) fn on_cancel(&self) {
        self.obj().note_pointer_cancel();
        self.end_selection_drag();
    }

    /// Swallows `gdk_button`'s next release under mouse tracking, so the
    /// program never sees half of a click Tililix kept.
    fn swallow_release(&self, gdk_button: u32) {
        let bit = 1u32.checked_shl(gdk_button).unwrap_or(0);
        self.swallowed_presses
            .set(self.swallowed_presses.get() | bit);
    }

    /// Remembers `link` for the menu's link items and asks the tab for the
    /// context menu at logical `(x, y)`.
    fn show_context_menu(&self, link: Option<super::links::PressedLink>, x: f64, y: f64) {
        *self.sel.context_link.borrow_mut() = link;
        self.obj()
            .emit_by_name::<()>("context-menu-requested", &[&x, &y]);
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

        // --- Mouse click (selection, Ctrl+click link opening, context menu) ---
        let click_gesture = gtk4::GestureClick::new();
        click_gesture.set_button(0);
        let weak_widget = widget.downgrade();
        click_gesture.connect_pressed(move |gesture, n_press, x, y| {
            let Some(widget) = weak_widget.upgrade() else {
                return;
            };
            let modifier = gesture
                .current_event()
                .map(|ev| ev.modifier_state())
                .unwrap_or(gdk4::ModifierType::empty());
            // A click on a terminal is a deliberate move: the keys leave the
            // find card of the pane that had them, and of this one.
            widget.release_card_keys();
            let tab = widget
                .ancestor(crate::tab::TabWidget::static_type())
                .and_downcast::<crate::tab::TabWidget>();
            if let Some(focused) = tab.and_then(|t| t.terminal_for(t.focused_pane())) {
                focused.release_card_keys();
            }
            widget
                .imp()
                .on_press(gesture.current_button(), n_press, x, y, modifier);
        });

        // --- Mouse button release (forwarded when mouse tracking is active) ---
        let weak_widget = widget.downgrade();
        click_gesture.connect_released(move |gesture, _n_press, x, y| {
            let Some(widget) = weak_widget.upgrade() else {
                return;
            };
            let modifier = gesture
                .current_event()
                .map(|ev| ev.modifier_state())
                .unwrap_or(gdk4::ModifierType::empty());
            widget
                .imp()
                .on_release(gesture.current_button(), x, y, modifier);
        });
        let weak_widget = widget.downgrade();
        click_gesture.connect_cancel(move |_, _| {
            if let Some(widget) = weak_widget.upgrade() {
                widget.imp().on_cancel();
            }
        });
        widget.add_controller(click_gesture);

        // --- Mouse motion (link hover + selection drag) ---
        let motion_controller = gtk4::EventControllerMotion::new();
        let weak_widget = widget.downgrade();
        motion_controller.connect_motion(move |ctrl, x, y| {
            let Some(widget) = weak_widget.upgrade() else {
                return;
            };
            let modifier = ctrl
                .current_event()
                .map(|ev| ev.modifier_state())
                .unwrap_or(gdk4::ModifierType::empty());
            widget.imp().on_motion(x, y, modifier);
        });
        let weak_widget = widget.downgrade();
        motion_controller.connect_leave(move |_| {
            if let Some(widget) = weak_widget.upgrade() {
                widget.imp().on_leave();
            }
        });
        widget.add_controller(motion_controller);
    }
}
