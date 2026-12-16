//! Keyboard input: the input method first, then keybindings, then key
//! encoding. Key repeat is left to GTK and the display server.

use glib::subclass::prelude::*;
use gtk4::prelude::*;
use tililix_core::bench::LockSite;

/// Keys that only modify others: never typing.
fn is_modifier_key(keyval: gdk4::Key) -> bool {
    matches!(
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
    )
}

impl super::TerminalWidget {
    /// Attaches the key controller. A press goes through the input method,
    /// then the keybind resolver, then the encoder; a release through the
    /// input method and the encoder (Kitty keyboard protocol).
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

            let is_modifier = is_modifier_key(keyval);
            if matches!(keyval, gdk4::Key::Control_L | gdk4::Key::Control_R) {
                imp.on_ctrl_press();
            }

            // Do NOT snap the viewport yet — the keybind resolver must run
            // first so actions like copy read the correct scrollback content.
            imp.keep_cursor_visible_while_typing();

            // The input method sees the key first. It may own it (part of a
            // composition) or hand back the text it committed for it.
            let event = ctrl.current_event();
            let Some(commit) = imp.filter_key_through_im(event.as_ref()) else {
                return glib::Propagation::Stop;
            };

            // Keybind resolver runs BEFORE snapping to bottom and
            // BEFORE clearing the selection, so that performable
            // actions like copy can read the current viewport and
            // selection state.
            let combo = crate::keybinds::key_combo_from_gdk(keyval, state);
            // NOTE: The MutexGuard is held during try_perform_action dispatch.
            // Action handlers must never re-enter keybinds() or reload_keybinds()
            // — the Mutex is non-reentrant and would deadlock on the same thread.
            let performed = {
                let guard = crate::keybinds::keybinds();
                let layout_keys = || {
                    let layout = event
                        .clone()
                        .and_then(|event| event.downcast::<gdk4::KeyEvent>().ok())
                        .map_or(0, |event| event.layout());
                    crate::keybinds::layout_keys(&widget.display(), keycode, layout)
                };
                let bound =
                    crate::keybinds::lookup_layout_aware(combo, layout_keys, |c| guard.lookup(c));
                bound.is_some_and(|bound| match bound.mode {
                    tililix_core::ConsumptionMode::Consumed => {
                        let _ = widget.try_perform_action(&bound.action);
                        true
                    }
                    // Cannot perform -> fall through to encoder
                    tililix_core::ConsumptionMode::Performable => {
                        widget.try_perform_action(&bound.action)
                    }
                })
            };
            if performed {
                // The IM's text for the bound key itself goes with the key;
                // other text it flushed (a pending dead key) is still typed.
                // After the action: typing clears the selection a copy reads.
                if !super::ime::key_owns_text(&commit, keyval) {
                    imp.commit_text(&commit);
                }
                // Outside the keybinds lock: resetting the IM may commit text.
                imp.reset_im_after_shortcut();
                return glib::Propagation::Stop;
            }

            // Non-modifier, non-bound keys are actual typing. This runs
            // AFTER the keybind resolver so that actions like copy work
            // correctly while scrolled and still see the selection.
            if !is_modifier {
                imp.on_typing();
            }

            // Encode under the lock: the encoder reads the keyboard modes.
            let composing = imp.ime.composing.get();
            let encoded = imp.with_terminal(LockSite::Key, |t| {
                let mut input_ref = imp.input.borrow_mut();
                let input = input_ref.as_mut()?;
                Some(input.encode_key_press(keyval, keycode, state, &commit, composing, t))
            });
            let Some(outcome) = encoded.flatten() else {
                // No encoder yet: the IM's text is still typed.
                if commit.is_empty() {
                    return glib::Propagation::Proceed;
                }
                imp.commit_text(&commit);
                return glib::Propagation::Stop;
            };

            match outcome {
                crate::input::KeyOutcome::Bytes(bytes) => {
                    #[cfg(feature = "bench")]
                    if let [b'a'..=b'z'] = bytes.as_slice() {
                        imp.bench.borrow_mut().expect_echo();
                    }
                    // A modifier alone (Kitty reports it) changes no cell the user typed.
                    if is_modifier {
                        imp.send_pty_bytes(bytes);
                    } else {
                        imp.send_typed_bytes(bytes);
                    }
                }
                // Typed text with a newline or Tab: the paste policy decides, after the lock
                // is released (it reads the bracketed-paste mode itself).
                crate::input::KeyOutcome::Paste(text) => {
                    imp.paste_typed_text(&text);
                }
                // The key encodes to nothing; text the IM committed is not.
                crate::input::KeyOutcome::Nothing => imp.commit_text(&commit),
            }

            glib::Propagation::Stop
        });

        // --- Key release (needed for Kitty keyboard protocol) ---
        let weak_widget = widget.downgrade();
        key_controller.connect_key_released(move |ctrl, keyval, keycode, state| {
            let Some(widget) = weak_widget.upgrade() else {
                return;
            };
            let imp = widget.imp();

            // A release the input method owns (inside a composition) is not
            // reported; text it committed on a release is not dropped.
            let Some(commit) = imp.filter_key_through_im(ctrl.current_event().as_ref()) else {
                return;
            };
            imp.commit_text(&commit);

            let composing = imp.ime.composing.get();
            let bytes = imp
                .with_terminal(LockSite::Key, |t| {
                    let mut input_ref = imp.input.borrow_mut();
                    let input = input_ref.as_mut()?;
                    input.encode_key_release(keyval, keycode, state, composing, t)
                })
                .flatten();

            if let Some(bytes) = bytes {
                imp.send_pty_bytes(bytes);
            }
        });

        widget.add_controller(key_controller);
    }
}
