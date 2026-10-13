//! Keyboard and mouse input encoding via the ghostty key/mouse encoder APIs.
//!
//! Replaces the minimal hand-rolled key-to-byte-sequence table with the full
//! ghostty key encoder pipeline. This gives us automatic support for:
//! - Application cursor mode (DECCKM)
//! - Kitty keyboard protocol (all flags)
//! - Key release events
//! - Modifier side bits, CapsLock/NumLock reporting
//! - Numpad disambiguation

use std::collections::HashSet;
use std::os::raw::c_void;

use gtk4::gdk;
use tililix_vt::ffi;

/// Result of encoding a scroll wheel event.
pub enum ScrollAction {
    /// Write these bytes to the PTY (mouse tracking is active).
    WriteBytes(Vec<u8>),
    /// Scroll the viewport by this many rows (no mouse tracking).
    ScrollViewport(isize),
}

/// Wraps the ghostty key encoder, key event, mouse encoder, and mouse event
/// handles, providing a safe interface for encoding GDK key and mouse events
/// into PTY bytes.
pub struct GhosttyInput {
    key_encoder: ffi::GhosttyKeyEncoder,
    key_event: tililix_vt::KeyEvent,
    mouse_encoder: ffi::GhosttyMouseEncoder,
    mouse_event: ffi::GhosttyMouseEvent,
    /// Track currently-pressed hardware keycodes to detect repeats.
    pressed_keys: HashSet<u32>,
}

// Safety: The FFI handles are exclusively owned and not shared.
unsafe impl Send for GhosttyInput {}

impl Default for GhosttyInput {
    fn default() -> Self {
        Self::new()
    }
}

impl GhosttyInput {
    /// Create a new GhosttyInput with all encoder/event handles allocated.
    pub fn new() -> Self {
        let mut key_encoder: ffi::GhosttyKeyEncoder = std::ptr::null_mut();
        let rc = unsafe { ffi::ghostty_key_encoder_new(std::ptr::null(), &mut key_encoder) };
        assert_eq!(
            rc,
            ffi::GHOSTTY_SUCCESS,
            "ghostty_key_encoder_new failed: {rc}"
        );

        let key_event = tililix_vt::KeyEvent::new().expect("ghostty_key_event_new failed");

        let mut mouse_encoder: ffi::GhosttyMouseEncoder = std::ptr::null_mut();
        let rc = unsafe { ffi::ghostty_mouse_encoder_new(std::ptr::null(), &mut mouse_encoder) };
        assert_eq!(
            rc,
            ffi::GHOSTTY_SUCCESS,
            "ghostty_mouse_encoder_new failed: {rc}"
        );

        let mut mouse_event: ffi::GhosttyMouseEvent = std::ptr::null_mut();
        let rc = unsafe { ffi::ghostty_mouse_event_new(std::ptr::null(), &mut mouse_event) };
        assert_eq!(
            rc,
            ffi::GHOSTTY_SUCCESS,
            "ghostty_mouse_event_new failed: {rc}"
        );

        Self {
            key_encoder,
            key_event,
            mouse_encoder,
            mouse_event,
            pressed_keys: HashSet::new(),
        }
    }

    /// Encode a key-pressed event into PTY bytes.
    ///
    /// `commit` is the text the input method committed for this key; empty
    /// means the keyval's own character. `composing` says a composition is in
    /// progress: only modifier keys are then encoded, and no text is sent.
    /// Text the encoder cannot fit in its buffer (a long commit) is sent
    /// as is. `None` when the key produces nothing.
    ///
    /// Reads `terminal`'s modes during the call, so call it inside `with_terminal`.
    pub fn encode_key_press(
        &mut self,
        keyval: gdk::Key,
        keycode: u32,
        state: gdk::ModifierType,
        commit: &str,
        composing: bool,
        terminal: &tililix_vt::Terminal,
    ) -> Option<Vec<u8>> {
        let is_repeat = self.pressed_keys.contains(&keycode);
        if !is_repeat {
            self.pressed_keys.insert(keycode);
        }

        let action = if is_repeat {
            ffi::GHOSTTY_KEY_ACTION_REPEAT
        } else {
            ffi::GHOSTTY_KEY_ACTION_PRESS
        };

        let text = if commit.is_empty() {
            keyval_text(keyval)
        } else {
            Some(commit.to_owned())
        };
        self.encode_key_inner(
            keyval,
            keycode,
            state,
            terminal,
            action,
            text.as_deref(),
            composing,
        )
    }

    /// Encode a key-released event into PTY bytes.
    ///
    /// Only produces output when the Kitty keyboard protocol requests release
    /// events. Always safe to call.
    ///
    /// Reads `terminal`'s modes during the call, so call it inside `with_terminal`.
    pub fn encode_key_release(
        &mut self,
        keyval: gdk::Key,
        keycode: u32,
        state: gdk::ModifierType,
        composing: bool,
        terminal: &tililix_vt::Terminal,
    ) -> Option<Vec<u8>> {
        self.pressed_keys.remove(&keycode);
        self.encode_key_inner(
            keyval,
            keycode,
            state,
            terminal,
            ffi::GHOSTTY_KEY_ACTION_RELEASE,
            None,
            composing,
        )
    }

    /// Encode a scroll wheel event.
    ///
    /// When mouse tracking is active, scrolls are forwarded to the application
    /// as button 4/5 press+release. Otherwise, the caller should scroll the
    /// viewport by the returned delta.
    ///
    /// Reads `terminal`'s modes during the call, so call it inside `with_terminal`.
    #[allow(clippy::too_many_arguments)]
    pub fn encode_scroll(
        &mut self,
        dy: f64,
        position: (f64, f64),
        modifier: gdk::ModifierType,
        terminal: &tililix_vt::Terminal,
        mouse_tracking: bool,
        screen_size: (u32, u32),
        cell_size: (u32, u32),
    ) -> ScrollAction {
        if mouse_tracking {
            self.sync_mouse_encoder(terminal, screen_size, cell_size);

            let mods = gdk_mods_to_ghostty(modifier, 0);
            let scroll_btn = if dy < 0.0 {
                ffi::GHOSTTY_MOUSE_BUTTON_FOUR
            } else {
                ffi::GHOSTTY_MOUSE_BUTTON_FIVE
            };

            unsafe {
                ffi::ghostty_mouse_event_set_mods(self.mouse_event, mods);
                ffi::ghostty_mouse_event_set_position(
                    self.mouse_event,
                    ffi::GhosttyMousePosition {
                        x: position.0 as f32,
                        y: position.1 as f32,
                    },
                );
                ffi::ghostty_mouse_event_set_button(self.mouse_event, scroll_btn);
            }

            let mut result = Vec::new();

            unsafe {
                ffi::ghostty_mouse_event_set_action(
                    self.mouse_event,
                    ffi::GHOSTTY_MOUSE_ACTION_PRESS,
                );
            }
            if let Some(bytes) = self.mouse_encode() {
                result.extend_from_slice(&bytes);
            }

            unsafe {
                ffi::ghostty_mouse_event_set_action(
                    self.mouse_event,
                    ffi::GHOSTTY_MOUSE_ACTION_RELEASE,
                );
            }
            if let Some(bytes) = self.mouse_encode() {
                result.extend_from_slice(&bytes);
            }

            if result.is_empty() {
                let rows = if dy < 0.0 { -3 } else { 3 };
                ScrollAction::ScrollViewport(rows)
            } else {
                ScrollAction::WriteBytes(result)
            }
        } else {
            let rows = if dy < 0.0 { -3 } else { 3 };
            ScrollAction::ScrollViewport(rows)
        }
    }

    /// Encode a mouse button press or release.
    ///
    /// Maps a GDK button number (1=left, 2=middle, 3=right) to the ghostty
    /// button constant, encodes the event, and returns the bytes to write
    /// to the PTY. Returns `None` if the encoder produces no output.
    ///
    /// Reads `terminal`'s modes during the call, so call it inside `with_terminal`.
    #[allow(clippy::too_many_arguments)]
    pub fn encode_mouse_button(
        &mut self,
        gdk_button: u32,
        action: i32,
        position: (f64, f64),
        modifier: gdk::ModifierType,
        terminal: &tililix_vt::Terminal,
        screen_size: (u32, u32),
        cell_size: (u32, u32),
    ) -> Option<Vec<u8>> {
        self.sync_mouse_encoder(terminal, screen_size, cell_size);

        let button = gdk_button_to_ghostty(gdk_button);
        let mods = gdk_mods_to_ghostty(modifier, 0);

        unsafe {
            ffi::ghostty_mouse_event_set_button(self.mouse_event, button);
            ffi::ghostty_mouse_event_set_action(self.mouse_event, action);
            ffi::ghostty_mouse_event_set_mods(self.mouse_event, mods);
            ffi::ghostty_mouse_event_set_position(
                self.mouse_event,
                ffi::GhosttyMousePosition {
                    x: position.0 as f32,
                    y: position.1 as f32,
                },
            );
        }

        self.mouse_encode()
    }

    /// Encode a mouse motion event (pointer moved while a button may be held).
    ///
    /// Returns `None` if the encoder produces no output (e.g. motion tracking
    /// is not enabled by the application).
    ///
    /// Reads `terminal`'s modes during the call, so call it inside `with_terminal`.
    #[allow(clippy::too_many_arguments)]
    pub fn encode_mouse_motion(
        &mut self,
        position: (f64, f64),
        modifier: gdk::ModifierType,
        terminal: &tililix_vt::Terminal,
        screen_size: (u32, u32),
        cell_size: (u32, u32),
    ) -> Option<Vec<u8>> {
        self.sync_mouse_encoder(terminal, screen_size, cell_size);

        let mods = gdk_mods_to_ghostty(modifier, 0);

        unsafe {
            ffi::ghostty_mouse_event_set_action(self.mouse_event, ffi::GHOSTTY_MOUSE_ACTION_MOTION);
            ffi::ghostty_mouse_event_set_mods(self.mouse_event, mods);
            ffi::ghostty_mouse_event_set_position(
                self.mouse_event,
                ffi::GhosttyMousePosition {
                    x: position.0 as f32,
                    y: position.1 as f32,
                },
            );
        }

        self.mouse_encode()
    }

    // -----------------------------------------------------------------------
    // Private helpers (keyboard)
    // -----------------------------------------------------------------------

    /// Encodes one key event; `text` is `None` for releases.
    #[allow(clippy::too_many_arguments)]
    fn encode_key_inner(
        &mut self,
        keyval: gdk::Key,
        keycode: u32,
        state: gdk::ModifierType,
        terminal: &tililix_vt::Terminal,
        action: i32,
        text: Option<&str>,
        composing: bool,
    ) -> Option<Vec<u8>> {
        // 1. Sync encoder from terminal state.
        unsafe {
            ffi::ghostty_key_encoder_setopt_from_terminal(self.key_encoder, terminal.raw_handle());
        }

        // 2. Map GDK keyval to GHOSTTY_KEY, then refine with hardware keycode.
        let mut gkey = gdk_keyval_to_ghostty(keyval);
        gkey = refine_key_with_keycode(gkey, keycode);

        // 3. Set key and action.
        unsafe {
            ffi::ghostty_key_event_set_key(self.key_event.as_raw(), gkey);
            ffi::ghostty_key_event_set_action(self.key_event.as_raw(), action);
        }

        // 4. Build modifier bitmask.
        let mods = gdk_mods_to_ghostty(state, keycode);
        unsafe {
            ffi::ghostty_key_event_set_mods(self.key_event.as_raw(), mods);
        }

        // 5. Unshifted codepoint for the Kitty protocol.
        let ucp = unshifted_codepoint(keyval);
        unsafe {
            ffi::ghostty_key_event_set_unshifted_codepoint(self.key_event.as_raw(), ucp);
        }

        // 6. Consumed modifiers.
        let consumed = if ucp != 0 && (mods & ffi::GHOSTTY_MODS_SHIFT) != 0 {
            ffi::GHOSTTY_MODS_SHIFT
        } else {
            0
        };
        unsafe {
            ffi::ghostty_key_event_set_consumed_mods(self.key_event.as_raw(), consumed);
        }

        // 7. Composition state from the input method.
        self.key_event.set_composing(composing);

        // 8. The key's text (press/repeat only); the event keeps its own copy.
        self.key_event.set_utf8(text.unwrap_or(""));

        // 9. Encode via the ghostty encoder.
        let mut buf = [0u8; 128];
        let mut written: usize = 0;
        let rc = unsafe {
            ffi::ghostty_key_encoder_encode(
                self.key_encoder,
                self.key_event.as_raw(),
                buf.as_mut_ptr(),
                buf.len(),
                &mut written,
            )
        };

        if rc == ffi::GHOSTTY_SUCCESS && written > 0 {
            return Some(buf[..written].to_vec());
        }

        // 10. Nothing encoded, or text too long for the buffer (a long
        //     input-method commit): the text itself, never while composing.
        if composing {
            return None;
        }
        text.filter(|t| !t.is_empty())
            .map(|t| t.as_bytes().to_vec())
    }

    // -----------------------------------------------------------------------
    // Private helpers (mouse)
    // -----------------------------------------------------------------------

    /// Sync mouse encoder options from the terminal and current dimensions.
    fn sync_mouse_encoder(
        &self,
        terminal: &tililix_vt::Terminal,
        screen_size: (u32, u32),
        cell_size: (u32, u32),
    ) {
        unsafe {
            ffi::ghostty_mouse_encoder_setopt_from_terminal(
                self.mouse_encoder,
                terminal.raw_handle(),
            );
        }

        let enc_size = ffi::GhosttyMouseEncoderSize {
            size: std::mem::size_of::<ffi::GhosttyMouseEncoderSize>(),
            screen_width: screen_size.0,
            screen_height: screen_size.1,
            cell_width: cell_size.0,
            cell_height: cell_size.1,
            padding_top: 0,
            padding_bottom: 0,
            padding_right: 0,
            padding_left: 0,
        };
        unsafe {
            ffi::ghostty_mouse_encoder_setopt(
                self.mouse_encoder,
                ffi::GHOSTTY_MOUSE_ENCODER_OPT_SIZE,
                &enc_size as *const ffi::GhosttyMouseEncoderSize as *const c_void,
            );
        }
    }

    /// Encode the current mouse event via the ghostty mouse encoder.
    fn mouse_encode(&self) -> Option<Vec<u8>> {
        let mut buf = [0u8; 128];
        let mut written: usize = 0;
        let rc = unsafe {
            ffi::ghostty_mouse_encoder_encode(
                self.mouse_encoder,
                self.mouse_event,
                buf.as_mut_ptr(),
                buf.len(),
                &mut written,
            )
        };
        if rc == ffi::GHOSTTY_SUCCESS && written > 0 {
            Some(buf[..written].to_vec())
        } else {
            None
        }
    }
}

impl Drop for GhosttyInput {
    fn drop(&mut self) {
        unsafe {
            ffi::ghostty_mouse_event_free(self.mouse_event);
            ffi::ghostty_mouse_encoder_free(self.mouse_encoder);
            ffi::ghostty_key_encoder_free(self.key_encoder);
        }
    }
}

// ---------------------------------------------------------------------------
// GDK keyval -> GhosttyKey mapping
// ---------------------------------------------------------------------------

/// Map a GDK key symbol to a GhosttyKey constant.
///
/// Uses named key comparison first, then `keyval.name()` string matching
/// for character keys.
fn gdk_keyval_to_ghostty(keyval: gdk::Key) -> i32 {
    let key = gdk_named_key_to_ghostty(keyval);
    if key != ffi::GHOSTTY_KEY_UNIDENTIFIED {
        return key;
    }

    if let Some(name) = keyval.name() {
        return gdk_keyname_to_ghostty(&name);
    }

    ffi::GHOSTTY_KEY_UNIDENTIFIED
}

/// Map GDK named keys (non-character) to GhosttyKey constants.
fn gdk_named_key_to_ghostty(keyval: gdk::Key) -> i32 {
    if keyval == gdk::Key::space {
        return ffi::GHOSTTY_KEY_SPACE;
    }
    if keyval == gdk::Key::Return {
        return ffi::GHOSTTY_KEY_ENTER;
    }
    if keyval == gdk::Key::Tab || keyval == gdk::Key::ISO_Left_Tab {
        return ffi::GHOSTTY_KEY_TAB;
    }
    if keyval == gdk::Key::BackSpace {
        return ffi::GHOSTTY_KEY_BACKSPACE;
    }
    if keyval == gdk::Key::Delete {
        return ffi::GHOSTTY_KEY_DELETE;
    }
    if keyval == gdk::Key::Escape {
        return ffi::GHOSTTY_KEY_ESCAPE;
    }

    // Arrow keys
    if keyval == gdk::Key::Up {
        return ffi::GHOSTTY_KEY_ARROW_UP;
    }
    if keyval == gdk::Key::Down {
        return ffi::GHOSTTY_KEY_ARROW_DOWN;
    }
    if keyval == gdk::Key::Left {
        return ffi::GHOSTTY_KEY_ARROW_LEFT;
    }
    if keyval == gdk::Key::Right {
        return ffi::GHOSTTY_KEY_ARROW_RIGHT;
    }

    // Control pad
    if keyval == gdk::Key::Home {
        return ffi::GHOSTTY_KEY_HOME;
    }
    if keyval == gdk::Key::End {
        return ffi::GHOSTTY_KEY_END;
    }
    if keyval == gdk::Key::Page_Up {
        return ffi::GHOSTTY_KEY_PAGE_UP;
    }
    if keyval == gdk::Key::Page_Down {
        return ffi::GHOSTTY_KEY_PAGE_DOWN;
    }
    if keyval == gdk::Key::Insert {
        return ffi::GHOSTTY_KEY_INSERT;
    }

    // Lock keys
    if keyval == gdk::Key::Caps_Lock {
        return ffi::GHOSTTY_KEY_CAPS_LOCK;
    }
    if keyval == gdk::Key::Num_Lock {
        return ffi::GHOSTTY_KEY_NUM_LOCK;
    }
    if keyval == gdk::Key::Scroll_Lock {
        return ffi::GHOSTTY_KEY_SCROLL_LOCK;
    }
    if keyval == gdk::Key::Print {
        return ffi::GHOSTTY_KEY_PRINT_SCREEN;
    }
    if keyval == gdk::Key::Pause {
        return ffi::GHOSTTY_KEY_PAUSE;
    }
    if keyval == gdk::Key::Menu {
        return ffi::GHOSTTY_KEY_CONTEXT_MENU;
    }

    // Modifier keys
    if keyval == gdk::Key::Shift_L {
        return ffi::GHOSTTY_KEY_SHIFT_LEFT;
    }
    if keyval == gdk::Key::Shift_R {
        return ffi::GHOSTTY_KEY_SHIFT_RIGHT;
    }
    if keyval == gdk::Key::Control_L {
        return ffi::GHOSTTY_KEY_CONTROL_LEFT;
    }
    if keyval == gdk::Key::Control_R {
        return ffi::GHOSTTY_KEY_CONTROL_RIGHT;
    }
    if keyval == gdk::Key::Alt_L {
        return ffi::GHOSTTY_KEY_ALT_LEFT;
    }
    if keyval == gdk::Key::Alt_R {
        return ffi::GHOSTTY_KEY_ALT_RIGHT;
    }
    if keyval == gdk::Key::Super_L || keyval == gdk::Key::Meta_L {
        return ffi::GHOSTTY_KEY_META_LEFT;
    }
    if keyval == gdk::Key::Super_R || keyval == gdk::Key::Meta_R {
        return ffi::GHOSTTY_KEY_META_RIGHT;
    }

    // Function keys
    if keyval == gdk::Key::F1 {
        return ffi::GHOSTTY_KEY_F1;
    }
    if keyval == gdk::Key::F2 {
        return ffi::GHOSTTY_KEY_F2;
    }
    if keyval == gdk::Key::F3 {
        return ffi::GHOSTTY_KEY_F3;
    }
    if keyval == gdk::Key::F4 {
        return ffi::GHOSTTY_KEY_F4;
    }
    if keyval == gdk::Key::F5 {
        return ffi::GHOSTTY_KEY_F5;
    }
    if keyval == gdk::Key::F6 {
        return ffi::GHOSTTY_KEY_F6;
    }
    if keyval == gdk::Key::F7 {
        return ffi::GHOSTTY_KEY_F7;
    }
    if keyval == gdk::Key::F8 {
        return ffi::GHOSTTY_KEY_F8;
    }
    if keyval == gdk::Key::F9 {
        return ffi::GHOSTTY_KEY_F9;
    }
    if keyval == gdk::Key::F10 {
        return ffi::GHOSTTY_KEY_F10;
    }
    if keyval == gdk::Key::F11 {
        return ffi::GHOSTTY_KEY_F11;
    }
    if keyval == gdk::Key::F12 {
        return ffi::GHOSTTY_KEY_F12;
    }
    if keyval == gdk::Key::F13 {
        return ffi::GHOSTTY_KEY_F13;
    }
    if keyval == gdk::Key::F14 {
        return ffi::GHOSTTY_KEY_F14;
    }
    if keyval == gdk::Key::F15 {
        return ffi::GHOSTTY_KEY_F15;
    }
    if keyval == gdk::Key::F16 {
        return ffi::GHOSTTY_KEY_F16;
    }
    if keyval == gdk::Key::F17 {
        return ffi::GHOSTTY_KEY_F17;
    }
    if keyval == gdk::Key::F18 {
        return ffi::GHOSTTY_KEY_F18;
    }
    if keyval == gdk::Key::F19 {
        return ffi::GHOSTTY_KEY_F19;
    }
    if keyval == gdk::Key::F20 {
        return ffi::GHOSTTY_KEY_F20;
    }
    if keyval == gdk::Key::F21 {
        return ffi::GHOSTTY_KEY_F21;
    }
    if keyval == gdk::Key::F22 {
        return ffi::GHOSTTY_KEY_F22;
    }
    if keyval == gdk::Key::F23 {
        return ffi::GHOSTTY_KEY_F23;
    }
    if keyval == gdk::Key::F24 {
        return ffi::GHOSTTY_KEY_F24;
    }

    // Numpad keys
    if keyval == gdk::Key::KP_0 {
        return ffi::GHOSTTY_KEY_NUMPAD_0;
    }
    if keyval == gdk::Key::KP_1 {
        return ffi::GHOSTTY_KEY_NUMPAD_1;
    }
    if keyval == gdk::Key::KP_2 {
        return ffi::GHOSTTY_KEY_NUMPAD_2;
    }
    if keyval == gdk::Key::KP_3 {
        return ffi::GHOSTTY_KEY_NUMPAD_3;
    }
    if keyval == gdk::Key::KP_4 {
        return ffi::GHOSTTY_KEY_NUMPAD_4;
    }
    if keyval == gdk::Key::KP_5 {
        return ffi::GHOSTTY_KEY_NUMPAD_5;
    }
    if keyval == gdk::Key::KP_6 {
        return ffi::GHOSTTY_KEY_NUMPAD_6;
    }
    if keyval == gdk::Key::KP_7 {
        return ffi::GHOSTTY_KEY_NUMPAD_7;
    }
    if keyval == gdk::Key::KP_8 {
        return ffi::GHOSTTY_KEY_NUMPAD_8;
    }
    if keyval == gdk::Key::KP_9 {
        return ffi::GHOSTTY_KEY_NUMPAD_9;
    }
    if keyval == gdk::Key::KP_Add {
        return ffi::GHOSTTY_KEY_NUMPAD_ADD;
    }
    if keyval == gdk::Key::KP_Subtract {
        return ffi::GHOSTTY_KEY_NUMPAD_SUBTRACT;
    }
    if keyval == gdk::Key::KP_Multiply {
        return ffi::GHOSTTY_KEY_NUMPAD_MULTIPLY;
    }
    if keyval == gdk::Key::KP_Divide {
        return ffi::GHOSTTY_KEY_NUMPAD_DIVIDE;
    }
    if keyval == gdk::Key::KP_Decimal {
        return ffi::GHOSTTY_KEY_NUMPAD_DECIMAL;
    }
    if keyval == gdk::Key::KP_Enter {
        return ffi::GHOSTTY_KEY_NUMPAD_ENTER;
    }
    if keyval == gdk::Key::KP_Equal {
        return ffi::GHOSTTY_KEY_NUMPAD_EQUAL;
    }

    ffi::GHOSTTY_KEY_UNIDENTIFIED
}

/// Map GDK key name strings to GhosttyKey constants.
///
/// Handles letters, digits, and symbol keys via the keyval name string.
fn gdk_keyname_to_ghostty(name: &str) -> i32 {
    match name.to_ascii_lowercase().as_str() {
        "a" => ffi::GHOSTTY_KEY_A,
        "b" => ffi::GHOSTTY_KEY_B,
        "c" => ffi::GHOSTTY_KEY_C,
        "d" => ffi::GHOSTTY_KEY_D,
        "e" => ffi::GHOSTTY_KEY_E,
        "f" => ffi::GHOSTTY_KEY_F,
        "g" => ffi::GHOSTTY_KEY_G,
        "h" => ffi::GHOSTTY_KEY_H,
        "i" => ffi::GHOSTTY_KEY_I,
        "j" => ffi::GHOSTTY_KEY_J,
        "k" => ffi::GHOSTTY_KEY_K,
        "l" => ffi::GHOSTTY_KEY_L,
        "m" => ffi::GHOSTTY_KEY_M,
        "n" => ffi::GHOSTTY_KEY_N,
        "o" => ffi::GHOSTTY_KEY_O,
        "p" => ffi::GHOSTTY_KEY_P,
        "q" => ffi::GHOSTTY_KEY_Q,
        "r" => ffi::GHOSTTY_KEY_R,
        "s" => ffi::GHOSTTY_KEY_S,
        "t" => ffi::GHOSTTY_KEY_T,
        "u" => ffi::GHOSTTY_KEY_U,
        "v" => ffi::GHOSTTY_KEY_V,
        "w" => ffi::GHOSTTY_KEY_W,
        "x" => ffi::GHOSTTY_KEY_X,
        "y" => ffi::GHOSTTY_KEY_Y,
        "z" => ffi::GHOSTTY_KEY_Z,

        "0" => ffi::GHOSTTY_KEY_DIGIT_0,
        "1" => ffi::GHOSTTY_KEY_DIGIT_1,
        "2" => ffi::GHOSTTY_KEY_DIGIT_2,
        "3" => ffi::GHOSTTY_KEY_DIGIT_3,
        "4" => ffi::GHOSTTY_KEY_DIGIT_4,
        "5" => ffi::GHOSTTY_KEY_DIGIT_5,
        "6" => ffi::GHOSTTY_KEY_DIGIT_6,
        "7" => ffi::GHOSTTY_KEY_DIGIT_7,
        "8" => ffi::GHOSTTY_KEY_DIGIT_8,
        "9" => ffi::GHOSTTY_KEY_DIGIT_9,

        // Shifted digit symbols map to the base digit key.
        "exclam" => ffi::GHOSTTY_KEY_DIGIT_1,
        "at" => ffi::GHOSTTY_KEY_DIGIT_2,
        "numbersign" => ffi::GHOSTTY_KEY_DIGIT_3,
        "dollar" => ffi::GHOSTTY_KEY_DIGIT_4,
        "percent" => ffi::GHOSTTY_KEY_DIGIT_5,
        "asciicircum" => ffi::GHOSTTY_KEY_DIGIT_6,
        "ampersand" => ffi::GHOSTTY_KEY_DIGIT_7,
        "asterisk" => ffi::GHOSTTY_KEY_DIGIT_8,
        "parenleft" => ffi::GHOSTTY_KEY_DIGIT_9,
        "parenright" => ffi::GHOSTTY_KEY_DIGIT_0,

        // Symbols — unshifted GDK names.
        "minus" => ffi::GHOSTTY_KEY_MINUS,
        "equal" => ffi::GHOSTTY_KEY_EQUAL,
        "bracketleft" => ffi::GHOSTTY_KEY_BRACKET_LEFT,
        "bracketright" => ffi::GHOSTTY_KEY_BRACKET_RIGHT,
        "backslash" => ffi::GHOSTTY_KEY_BACKSLASH,
        "semicolon" => ffi::GHOSTTY_KEY_SEMICOLON,
        "apostrophe" => ffi::GHOSTTY_KEY_QUOTE,
        "comma" => ffi::GHOSTTY_KEY_COMMA,
        "period" => ffi::GHOSTTY_KEY_PERIOD,
        "slash" => ffi::GHOSTTY_KEY_SLASH,
        "grave" => ffi::GHOSTTY_KEY_BACKQUOTE,

        // Shifted symbol variants.
        "underscore" => ffi::GHOSTTY_KEY_MINUS,
        "plus" => ffi::GHOSTTY_KEY_EQUAL,
        "braceleft" => ffi::GHOSTTY_KEY_BRACKET_LEFT,
        "braceright" => ffi::GHOSTTY_KEY_BRACKET_RIGHT,
        "bar" => ffi::GHOSTTY_KEY_BACKSLASH,
        "colon" => ffi::GHOSTTY_KEY_SEMICOLON,
        "quotedbl" => ffi::GHOSTTY_KEY_QUOTE,
        "less" => ffi::GHOSTTY_KEY_COMMA,
        "greater" => ffi::GHOSTTY_KEY_PERIOD,
        "question" => ffi::GHOSTTY_KEY_SLASH,
        "asciitilde" => ffi::GHOSTTY_KEY_BACKQUOTE,

        _ => ffi::GHOSTTY_KEY_UNIDENTIFIED,
    }
}

// ---------------------------------------------------------------------------
// Hardware keycode refinement (numpad + left/right modifiers)
// ---------------------------------------------------------------------------

/// Refine a GhosttyKey using the GDK hardware keycode.
///
/// XKB standard keycodes for numpad and modifier keys are stable across
/// standard keyboards on Linux.
fn refine_key_with_keycode(gkey: i32, keycode: u32) -> i32 {
    match keycode {
        87 => ffi::GHOSTTY_KEY_NUMPAD_1,
        88 => ffi::GHOSTTY_KEY_NUMPAD_2,
        89 => ffi::GHOSTTY_KEY_NUMPAD_3,
        83 => ffi::GHOSTTY_KEY_NUMPAD_4,
        84 => ffi::GHOSTTY_KEY_NUMPAD_5,
        85 => ffi::GHOSTTY_KEY_NUMPAD_6,
        79 => ffi::GHOSTTY_KEY_NUMPAD_7,
        80 => ffi::GHOSTTY_KEY_NUMPAD_8,
        81 => ffi::GHOSTTY_KEY_NUMPAD_9,
        90 => ffi::GHOSTTY_KEY_NUMPAD_0,
        86 => ffi::GHOSTTY_KEY_NUMPAD_ADD,
        82 => ffi::GHOSTTY_KEY_NUMPAD_SUBTRACT,
        63 => ffi::GHOSTTY_KEY_NUMPAD_MULTIPLY,
        106 => ffi::GHOSTTY_KEY_NUMPAD_DIVIDE,
        91 => ffi::GHOSTTY_KEY_NUMPAD_DECIMAL,
        104 => ffi::GHOSTTY_KEY_NUMPAD_ENTER,
        125 => ffi::GHOSTTY_KEY_NUMPAD_EQUAL,
        62 => ffi::GHOSTTY_KEY_SHIFT_RIGHT,
        105 => ffi::GHOSTTY_KEY_CONTROL_RIGHT,
        108 => ffi::GHOSTTY_KEY_ALT_RIGHT,
        134 => ffi::GHOSTTY_KEY_META_RIGHT,
        _ => gkey,
    }
}

// ---------------------------------------------------------------------------
// GDK modifiers -> GhosttyMods mapping
// ---------------------------------------------------------------------------

/// Map GDK modifier state to GhosttyMods bitmask.
///
/// Includes CapsLock and modifier side bits.
fn gdk_mods_to_ghostty(state: gdk::ModifierType, keycode: u32) -> ffi::GhosttyMods {
    let mut result: ffi::GhosttyMods = 0;

    if state.contains(gdk::ModifierType::SHIFT_MASK) {
        result |= ffi::GHOSTTY_MODS_SHIFT;
    }
    if state.contains(gdk::ModifierType::CONTROL_MASK) {
        result |= ffi::GHOSTTY_MODS_CTRL;
    }
    if state.contains(gdk::ModifierType::ALT_MASK) {
        result |= ffi::GHOSTTY_MODS_ALT;
    }
    if state.contains(gdk::ModifierType::SUPER_MASK) {
        result |= ffi::GHOSTTY_MODS_SUPER;
    }
    if state.contains(gdk::ModifierType::LOCK_MASK) {
        result |= ffi::GHOSTTY_MODS_CAPS_LOCK;
    }

    // Side bits from hardware keycode.
    match keycode {
        62 => result |= ffi::GHOSTTY_MODS_SHIFT_SIDE,
        105 => result |= ffi::GHOSTTY_MODS_CTRL_SIDE,
        108 => result |= ffi::GHOSTTY_MODS_ALT_SIDE,
        134 => result |= ffi::GHOSTTY_MODS_SUPER_SIDE,
        _ => {}
    }

    result
}

// ---------------------------------------------------------------------------
// Unshifted codepoint (for Kitty protocol)
// ---------------------------------------------------------------------------

/// The text a key types by itself: its character, unless it is a control
/// character (the encoder owns those).
fn keyval_text(keyval: gdk::Key) -> Option<String> {
    keyval
        .to_unicode()
        .filter(|ch| !ch.is_control())
        .map(String::from)
}

/// Return the unshifted codepoint for a key (the character with no modifiers
/// on a US layout).
fn unshifted_codepoint(keyval: gdk::Key) -> u32 {
    if keyval == gdk::Key::space {
        return ' ' as u32;
    }

    if let Some(name) = keyval.name() {
        return match name.to_ascii_lowercase().as_str() {
            "a" => 'a' as u32,
            "b" => 'b' as u32,
            "c" => 'c' as u32,
            "d" => 'd' as u32,
            "e" => 'e' as u32,
            "f" => 'f' as u32,
            "g" => 'g' as u32,
            "h" => 'h' as u32,
            "i" => 'i' as u32,
            "j" => 'j' as u32,
            "k" => 'k' as u32,
            "l" => 'l' as u32,
            "m" => 'm' as u32,
            "n" => 'n' as u32,
            "o" => 'o' as u32,
            "p" => 'p' as u32,
            "q" => 'q' as u32,
            "r" => 'r' as u32,
            "s" => 's' as u32,
            "t" => 't' as u32,
            "u" => 'u' as u32,
            "v" => 'v' as u32,
            "w" => 'w' as u32,
            "x" => 'x' as u32,
            "y" => 'y' as u32,
            "z" => 'z' as u32,
            "0" | "parenright" => '0' as u32,
            "1" | "exclam" => '1' as u32,
            "2" | "at" => '2' as u32,
            "3" | "numbersign" => '3' as u32,
            "4" | "dollar" => '4' as u32,
            "5" | "percent" => '5' as u32,
            "6" | "asciicircum" => '6' as u32,
            "7" | "ampersand" => '7' as u32,
            "8" | "asterisk" => '8' as u32,
            "9" | "parenleft" => '9' as u32,
            "minus" | "underscore" => '-' as u32,
            "equal" | "plus" => '=' as u32,
            "bracketleft" | "braceleft" => '[' as u32,
            "bracketright" | "braceright" => ']' as u32,
            "backslash" | "bar" => '\\' as u32,
            "semicolon" | "colon" => ';' as u32,
            "apostrophe" | "quotedbl" => '\'' as u32,
            "comma" | "less" => ',' as u32,
            "period" | "greater" => '.' as u32,
            "slash" | "question" => '/' as u32,
            "grave" | "asciitilde" => '`' as u32,
            _ => 0,
        };
    }

    0
}

// ---------------------------------------------------------------------------
// GDK button number -> GhosttyMouseButton mapping
// ---------------------------------------------------------------------------

/// Map a GDK button number to a GhosttyMouseButton constant.
fn gdk_button_to_ghostty(button: u32) -> i32 {
    match button {
        1 => ffi::GHOSTTY_MOUSE_BUTTON_LEFT,
        2 => ffi::GHOSTTY_MOUSE_BUTTON_MIDDLE,
        3 => ffi::GHOSTTY_MOUSE_BUTTON_RIGHT,
        4 => ffi::GHOSTTY_MOUSE_BUTTON_FOUR,
        5 => ffi::GHOSTTY_MOUSE_BUTTON_FIVE,
        6 => ffi::GHOSTTY_MOUSE_BUTTON_SIX,
        7 => ffi::GHOSTTY_MOUSE_BUTTON_SEVEN,
        8 => ffi::GHOSTTY_MOUSE_BUTTON_EIGHT,
        9 => ffi::GHOSTTY_MOUSE_BUTTON_NINE,
        10 => ffi::GHOSTTY_MOUSE_BUTTON_TEN,
        11 => ffi::GHOSTTY_MOUSE_BUTTON_ELEVEN,
        _ => ffi::GHOSTTY_MOUSE_BUTTON_UNKNOWN,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Collects every `.rs` file under `dir`.
    fn rust_files(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
        for entry in std::fs::read_dir(dir).expect("read the source dir") {
            let path = entry.expect("dir entry").path();
            if path.is_dir() {
                rust_files(&path, out);
            } else if path.extension().is_some_and(|e| e == "rs") {
                out.push(path);
            }
        }
    }

    fn terminal() -> tililix_vt::Terminal {
        tililix_vt::Terminal::new(24, 80, 0).expect("terminal")
    }

    #[test]
    fn a_letter_encodes_through_a_borrowed_terminal() {
        let terminal = terminal();
        let mut input = GhosttyInput::new();
        let bytes = input.encode_key_press(
            gdk::Key::a,
            38,
            gdk::ModifierType::empty(),
            "",
            false,
            &terminal,
        );
        assert_eq!(bytes.as_deref(), Some(&b"a"[..]));
    }

    /// The encoder reads the terminal's modes during the call.
    #[test]
    fn application_cursor_mode_reaches_the_key_encoder() {
        let mut terminal = terminal();
        terminal.feed(b"\x1b[?1h");
        let mut input = GhosttyInput::new();
        let bytes = input.encode_key_press(
            gdk::Key::Up,
            111,
            gdk::ModifierType::empty(),
            "",
            false,
            &terminal,
        );
        assert_eq!(bytes.as_deref(), Some(&b"\x1bOA"[..]));
    }

    #[test]
    fn mouse_reports_follow_the_terminal_mode() {
        let mut terminal = terminal();
        terminal.feed(b"\x1b[?1000h\x1b[?1006h");
        let mut input = GhosttyInput::new();
        let bytes = input.encode_mouse_button(
            1,
            ffi::GHOSTTY_MOUSE_ACTION_PRESS,
            (12.0, 20.0),
            gdk::ModifierType::empty(),
            &terminal,
            (640, 384),
            (8, 16),
        );
        assert!(
            bytes.as_deref().is_some_and(|b| b.starts_with(b"\x1b[<0;")),
            "{bytes:?}"
        );
    }

    /// Every raw-handle use stays in this file. Each encoder receives a
    /// `&Terminal`, which GTK code only has inside a terminal lock, so no
    /// raw handle can be used after the lock is released.
    #[test]
    fn no_raw_handle_escapes_the_encoders() {
        let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut files = Vec::new();
        rust_files(&src, &mut files);
        let offenders: Vec<_> = files
            .iter()
            .filter(|p| !p.ends_with("input.rs"))
            .filter(|p| {
                std::fs::read_to_string(p)
                    .expect("read a source file")
                    .contains("raw_handle()")
            })
            .collect();
        assert!(
            offenders.is_empty(),
            "raw_handle() outside input.rs: {offenders:?}"
        );
    }

    /// The text the input method committed for a key is the key's text,
    /// not the keyval's character.
    #[test]
    fn an_im_commit_replaces_the_keyval_text() {
        let terminal = terminal();
        let mut input = GhosttyInput::new();
        let bytes = input.encode_key_press(
            gdk::Key::e,
            26,
            gdk::ModifierType::empty(),
            "é",
            false,
            &terminal,
        );
        assert_eq!(bytes.as_deref(), Some("é".as_bytes()));
    }

    /// While the input method composes, a key sends nothing: no sequence and
    /// no raw-text fallback.
    #[test]
    fn a_key_typed_while_composing_sends_nothing() {
        let terminal = terminal();
        let mut input = GhosttyInput::new();
        let bytes = input.encode_key_press(
            gdk::Key::a,
            38,
            gdk::ModifierType::empty(),
            "",
            true,
            &terminal,
        );
        assert_eq!(bytes, None);
    }

    /// A commit longer than the encoder's 128-byte buffer arrives whole, as
    /// plain text.
    #[test]
    fn a_commit_longer_than_the_buffer_is_sent_as_text() {
        let terminal = terminal();
        let mut input = GhosttyInput::new();
        let commit = "語".repeat(100);
        let bytes = input.encode_key_press(
            gdk::Key::a,
            38,
            gdk::ModifierType::empty(),
            &commit,
            false,
            &terminal,
        );
        assert_eq!(bytes.as_deref(), Some(commit.as_bytes()));
    }
}
