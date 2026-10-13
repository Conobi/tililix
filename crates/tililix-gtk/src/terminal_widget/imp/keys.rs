//! Keyboard input: keybindings first, then key encoding, plus the fallback
//! key repeat timer.

use glib::subclass::prelude::*;
use gtk4::prelude::*;
use tililix_core::bench::LockSite;

impl super::TerminalWidget {
    /// Start the fallback key repeat timer with the given bytes.
    ///
    /// GTK4's Wayland backend has a bug where a key release for key A
    /// cancels the repeat timer for key B if B was pressed before A's
    /// release arrived. This fallback timer re-sends the given bytes
    /// if GTK's repeat doesn't fire.
    fn start_key_repeat(&self, bytes: Vec<u8>) {
        self.cancel_repeat_timer();

        let weak = self.obj().downgrade();
        let delay = std::time::Duration::from_millis(500);
        let repeat_bytes = bytes;
        let source_id = glib::timeout_add_local_once(delay, move || {
            let Some(widget) = weak.upgrade() else {
                return;
            };
            let imp = widget.imp();

            let bytes_for_tick = repeat_bytes;
            let weak_inner = widget.downgrade();
            let rate = std::time::Duration::from_millis(33);
            let source_id = glib::timeout_add_local(rate, move || {
                let Some(widget) = weak_inner.upgrade() else {
                    return glib::ControlFlow::Break;
                };
                let imp = widget.imp();
                imp.send_pty_bytes(bytes_for_tick.clone());
                glib::ControlFlow::Continue
            });
            *imp.repeat_source.borrow_mut() = Some(source_id);
        });
        *self.repeat_source.borrow_mut() = Some(source_id);
    }

    /// Cancel the GLib fallback repeat timer source, if running.
    pub(super) fn cancel_repeat_timer(&self) {
        if let Some(source_id) = self.repeat_source.borrow_mut().take() {
            source_id.remove();
        }
    }

    /// Attaches the key controller: press runs the keybind resolver before
    /// encoding; release only encodes (Kitty keyboard protocol).
    pub(super) fn install_key_controller(&self) {
        let widget = self.obj();
        // --- Keyboard input ---
        let key_controller = gtk4::EventControllerKey::new();
        let weak_widget = widget.downgrade();
        key_controller.connect_key_pressed(move |ctrl, keyval, keycode, state| {
            let Some(widget) = weak_widget.upgrade() else {
                return glib::Propagation::Proceed;
            };
            let imp = widget.imp();
            #[cfg(feature = "bench")]
            crate::bench::key_pressed(imp.pane_number.get(), keyval);
            widget.note_shader_event(crate::shader_inputs::ShaderEvent::KeyPress);

            let is_modifier = matches!(
                keyval,
                gdk4::Key::Shift_L
                    | gdk4::Key::Shift_R
                    | gdk4::Key::Control_L
                    | gdk4::Key::Control_R
                    | gdk4::Key::Alt_L
                    | gdk4::Key::Alt_R
                    | gdk4::Key::Super_L
                    | gdk4::Key::Super_R
                    | gdk4::Key::Meta_L
                    | gdk4::Key::Meta_R
                    | gdk4::Key::Caps_Lock
                    | gdk4::Key::Num_Lock
            );

            // Do NOT snap the viewport yet — the keybind resolver must run
            // first so actions like copy read the correct scrollback content.
            // Keep cursor visible during typing without restarting the GLib
            // timer source on every keypress. The blink mode is the drawn
            // frame's, so no terminal access is needed here.
            if imp.snapshot().cursor().is_some_and(|c| c.blinking) {
                imp.focus.cursor_blink_visible.set(true);
                imp.focus
                    .last_keypress_time
                    .set(Some(std::time::Instant::now()));
            }

            // Keybind resolver runs BEFORE snapping to bottom and
            // BEFORE clearing the selection, so that performable
            // actions like copy can read the current viewport and
            // selection state.
            let combo = crate::keybinds::key_combo_from_gdk(keyval, state);
            // NOTE: The MutexGuard is held during try_perform_action dispatch.
            // Action handlers must never re-enter keybinds() or reload_keybinds()
            // — the Mutex is non-reentrant and would deadlock on the same thread.
            {
                let guard = crate::keybinds::keybinds();
                let layout_keys = || {
                    let layout = ctrl
                        .current_event()
                        .and_then(|event| event.downcast::<gdk4::KeyEvent>().ok())
                        .map_or(0, |event| event.layout());
                    crate::keybinds::layout_keys(&widget.display(), keycode, layout)
                };
                let bound =
                    crate::keybinds::lookup_layout_aware(combo, layout_keys, |c| guard.lookup(c));
                if let Some(bound) = bound {
                    match bound.mode {
                        tililix_core::ConsumptionMode::Consumed => {
                            let _ = widget.try_perform_action(&bound.action);
                            return glib::Propagation::Stop;
                        }
                        tililix_core::ConsumptionMode::Performable => {
                            if widget.try_perform_action(&bound.action) {
                                return glib::Propagation::Stop;
                            }
                            // Cannot perform -> fall through to encoder
                        }
                    }
                }
            }

            // Non-modifier, non-bound keys are actual typing. This runs
            // AFTER the keybind resolver so that actions like copy work
            // correctly while scrolled and still see the selection.
            if !is_modifier {
                imp.on_typing();
            }

            // Encode under the lock: the encoder reads the keyboard modes.
            let encoded = imp.with_terminal(LockSite::Key, |t| {
                let mut input_ref = imp.input.borrow_mut();
                let input = input_ref.as_mut()?;
                Some(input.encode_key_press(keyval, keycode, state, "", false, t))
            });
            let Some(bytes) = encoded.flatten() else {
                return glib::Propagation::Proceed;
            };

            let is_gtk_repeat = matches!(
                imp.key_repeat.borrow().on_gtk_repeat(keycode),
                tililix_core::RepeatAction::CancelTimer
            );
            if is_gtk_repeat {
                imp.cancel_repeat_timer();
            }

            if let Some(ref bytes) = bytes {
                #[cfg(feature = "bench")]
                if let [b'a'..=b'z'] = bytes.as_slice() {
                    imp.bench.borrow_mut().expect_echo();
                }
                imp.send_pty_bytes(bytes.clone());

                if !is_gtk_repeat && !is_modifier {
                    let action = imp.key_repeat.borrow_mut().arm(keycode, bytes.clone());
                    if let tililix_core::RepeatAction::Arm { bytes: arm_bytes } = action {
                        imp.start_key_repeat(arm_bytes);
                    }
                }
            }

            glib::Propagation::Stop
        });

        // --- Key release (needed for Kitty keyboard protocol) ---
        let weak_widget = widget.downgrade();
        key_controller.connect_key_released(move |_ctrl, keyval, keycode, state| {
            let Some(widget) = weak_widget.upgrade() else {
                return;
            };
            let imp = widget.imp();

            // Only cancel repeat for the key that was actually released.
            // A release for a DIFFERENT key must NOT cancel the repeat —
            // GTK4 Wayland has a bug where a stale release cancels the
            // repeat timer for a subsequently pressed key.
            let action = imp.key_repeat.borrow_mut().on_release(keycode);
            if matches!(action, tililix_core::RepeatAction::CancelTimer) {
                imp.cancel_repeat_timer();
            }

            let bytes = imp
                .with_terminal(LockSite::Key, |t| {
                    let mut input_ref = imp.input.borrow_mut();
                    let input = input_ref.as_mut()?;
                    input.encode_key_release(keyval, keycode, state, false, t)
                })
                .flatten();

            if let Some(bytes) = bytes {
                imp.send_pty_bytes(bytes);
            }
        });

        widget.add_controller(key_controller);
    }
}
