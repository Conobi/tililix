//! Key and mouse input encoding.
//!
//! Provides safe wrappers around the libghostty-vt key and mouse encoder APIs,
//! converting high-level key/mouse events into byte sequences suitable for
//! writing to the terminal's PTY.

use crate::ffi;
use crate::terminal::Terminal;
use crate::VtError;

// ---------------------------------------------------------------------------
// Key input
// ---------------------------------------------------------------------------

/// A key action type (press, release, or repeat).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyAction {
    /// Key was pressed.
    Press,
    /// Key was released.
    Release,
    /// Key is being held (repeat).
    Repeat,
}

impl KeyAction {
    /// Convert to the FFI constant.
    fn to_ffi(self) -> i32 {
        match self {
            KeyAction::Press => ffi::GHOSTTY_KEY_ACTION_PRESS,
            KeyAction::Release => ffi::GHOSTTY_KEY_ACTION_RELEASE,
            KeyAction::Repeat => ffi::GHOSTTY_KEY_ACTION_REPEAT,
        }
    }
}

/// Keyboard modifier flags.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Modifiers {
    /// Shift key pressed.
    pub shift: bool,
    /// Ctrl key pressed.
    pub ctrl: bool,
    /// Alt key pressed.
    pub alt: bool,
    /// Super/Meta key pressed.
    pub super_key: bool,
}

impl Modifiers {
    /// Convert to the FFI bitmask.
    fn to_ffi(self) -> ffi::GhosttyMods {
        let mut mods: ffi::GhosttyMods = 0;
        if self.shift {
            mods |= ffi::GHOSTTY_MODS_SHIFT;
        }
        if self.ctrl {
            mods |= ffi::GHOSTTY_MODS_CTRL;
        }
        if self.alt {
            mods |= ffi::GHOSTTY_MODS_ALT;
        }
        if self.super_key {
            mods |= ffi::GHOSTTY_MODS_SUPER;
        }
        mods
    }
}

/// A physical key code (W3C UI Events KeyboardEvent code).
///
/// Only a subset of commonly-used keys are enumerated here.
/// Use `Key::Raw(i32)` for any key code not in this enum.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Key {
    /// A letter key A-Z.
    Letter(char),
    /// Space bar.
    Space,
    /// Enter/Return.
    Enter,
    /// Backspace.
    Backspace,
    /// Tab.
    Tab,
    /// Escape.
    Escape,
    /// Arrow up.
    ArrowUp,
    /// Arrow down.
    ArrowDown,
    /// Arrow left.
    ArrowLeft,
    /// Arrow right.
    ArrowRight,
    /// Raw `GHOSTTY_KEY_*` code for keys not in this enum; a code outside
    /// the C enum is sent as `GHOSTTY_KEY_UNIDENTIFIED`.
    Raw(i32),
}

impl Key {
    /// Convert to the FFI key code.
    fn to_ffi(self) -> i32 {
        match self {
            Key::Letter(ch) => {
                let upper = ch.to_ascii_uppercase();
                if upper.is_ascii_uppercase() {
                    ffi::GHOSTTY_KEY_A + (upper as i32 - 'A' as i32)
                } else {
                    ffi::GHOSTTY_KEY_UNIDENTIFIED
                }
            }
            Key::Space => ffi::GHOSTTY_KEY_SPACE,
            Key::Enter => ffi::GHOSTTY_KEY_ENTER,
            Key::Backspace => ffi::GHOSTTY_KEY_BACKSPACE,
            Key::Tab => ffi::GHOSTTY_KEY_TAB,
            Key::Escape => ffi::GHOSTTY_KEY_ESCAPE,
            Key::ArrowUp => ffi::GHOSTTY_KEY_ARROW_UP,
            Key::ArrowDown => ffi::GHOSTTY_KEY_ARROW_DOWN,
            Key::ArrowLeft => ffi::GHOSTTY_KEY_ARROW_LEFT,
            Key::ArrowRight => ffi::GHOSTTY_KEY_ARROW_RIGHT,
            Key::Raw(code) => code,
        }
    }
}

/// Encodes key events into terminal byte sequences.
///
/// Create with [`KeyEncoder::new()`], optionally sync from a terminal with
/// [`KeyEncoder::sync_from_terminal()`], then encode events with
/// [`KeyEncoder::encode()`].
pub struct KeyEncoder {
    encoder: ffi::GhosttyKeyEncoder,
    event: ffi::GhosttyKeyEvent,
}

impl KeyEncoder {
    /// Create a new key encoder.
    pub fn new() -> Result<Self, VtError> {
        let encoder = ffi::key_encoder_new()
            .map_err(|rc| VtError::InitFailed("ghostty_key_encoder_new", rc))?;
        let event = match ffi::key_event_new() {
            Ok(event) => event,
            Err(rc) => {
                ffi::key_encoder_free(encoder);
                return Err(VtError::InitFailed("ghostty_key_event_new", rc));
            }
        };
        Ok(KeyEncoder { encoder, event })
    }

    /// Sync encoder options from a terminal's current mode state.
    ///
    /// Reads cursor key application mode, Kitty flags, etc. from the terminal.
    pub fn sync_from_terminal(&mut self, terminal: &Terminal) {
        ffi::key_encoder_set_from_terminal(self.encoder, terminal.raw_handle());
    }

    /// Encode a key event into a byte sequence.
    ///
    /// Returns the encoded bytes, or an empty vec if the key produces no output
    /// (e.g., bare modifier keys). `text` applies to this event only: `None`
    /// or `""` clears any text and unshifted codepoint from a previous call.
    pub fn encode(
        &mut self,
        key: Key,
        action: KeyAction,
        modifiers: Modifiers,
        text: Option<&str>,
    ) -> Result<Vec<u8>, VtError> {
        ffi::key_event_set_action(self.event, action.to_ffi());
        ffi::key_event_set_key(self.event, key.to_ffi());
        ffi::key_event_set_mods(self.event, modifiers.to_ffi());
        ffi::key_event_set_text(self.event, text);

        let mut buf = [0u8; 128];
        let (rc, written) = ffi::key_encoder_encode(self.encoder, self.event, &mut buf);

        if rc == ffi::GHOSTTY_SUCCESS {
            Ok(buf[..written].to_vec())
        } else if rc == ffi::GHOSTTY_OUT_OF_SPACE {
            // Retry with a larger buffer.
            let mut large_buf = vec![0u8; written];
            let (rc2, final_len) =
                ffi::key_encoder_encode(self.encoder, self.event, &mut large_buf);
            if rc2 == ffi::GHOSTTY_SUCCESS {
                large_buf.truncate(final_len);
                Ok(large_buf)
            } else {
                Err(VtError::EncodeFailed("key_encoder_encode", rc2))
            }
        } else {
            Err(VtError::EncodeFailed("key_encoder_encode", rc))
        }
    }

    /// Encodes `event`, set up by its caller, into `buf` (this encoder's
    /// own event is not used); returns the length written.
    pub fn encode_into(&mut self, event: &KeyEvent, buf: &mut [u8]) -> Result<usize, VtError> {
        match ffi::key_encoder_encode(self.encoder, event.raw, buf) {
            (ffi::GHOSTTY_SUCCESS, written) => Ok(written),
            (rc, _) => Err(VtError::EncodeFailed("key_encoder_encode", rc)),
        }
    }
}

impl Drop for KeyEncoder {
    fn drop(&mut self) {
        ffi::key_event_free(self.event);
        ffi::key_encoder_free(self.encoder);
    }
}

/// A key event its owner sets field by field (tililix-gtk's), encoded with
/// [`KeyEncoder::encode_into`]. It owns the event and a copy of the text:
/// libghostty keeps the text pointer without copying, so the copy lives
/// until the next [`KeyEvent::set_utf8`]. Every field keeps its value
/// until set again.
pub struct KeyEvent {
    raw: ffi::GhosttyKeyEvent,
    text: String,
}

impl KeyEvent {
    /// Allocates the event.
    pub fn new() -> Result<Self, VtError> {
        let raw =
            ffi::key_event_new().map_err(|rc| VtError::InitFailed("ghostty_key_event_new", rc))?;
        Ok(Self {
            raw,
            text: String::new(),
        })
    }

    /// Sets the key; `Key::Raw` takes any `GHOSTTY_KEY_*` code.
    pub fn set_key(&mut self, key: Key) {
        ffi::key_event_set_key(self.raw, key.to_ffi());
    }

    /// Sets the action.
    pub fn set_action(&mut self, action: KeyAction) {
        ffi::key_event_set_action(self.raw, action.to_ffi());
    }

    /// Sets the modifiers, as `GHOSTTY_MODS_*` bits (side and lock bits included).
    pub fn set_mods(&mut self, mods: ffi::GhosttyMods) {
        ffi::key_event_set_mods(self.raw, mods);
    }

    /// Sets the modifiers the event's text already accounts for (`GHOSTTY_MODS_*`).
    pub fn set_consumed_mods(&mut self, mods: ffi::GhosttyMods) {
        ffi::key_event_set_consumed_mods(self.raw, mods);
    }

    /// Sets the codepoint the key produces without modifiers, for the Kitty
    /// protocol; 0 for none.
    pub fn set_unshifted_codepoint(&mut self, codepoint: u32) {
        ffi::key_event_set_unshifted_codepoint(self.raw, codepoint);
    }

    /// Marks the event as typed during an input-method composition: the
    /// encoder then encodes only modifier keys.
    pub fn set_composing(&mut self, composing: bool) {
        ffi::key_event_set_composing(self.raw, composing);
    }

    /// Sets the event's text (`""` clears it); the unshifted codepoint is
    /// left alone.
    pub fn set_utf8(&mut self, text: &str) {
        self.text.clear();
        self.text.push_str(text);
        ffi::key_event_set_utf8(self.raw, &self.text);
    }
}

impl Drop for KeyEvent {
    fn drop(&mut self) {
        ffi::key_event_free(self.raw);
    }
}

// ---------------------------------------------------------------------------
// Mouse input
// ---------------------------------------------------------------------------

/// Mouse button identity.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MouseButton {
    /// Left mouse button.
    Left,
    /// Right mouse button.
    Right,
    /// Middle mouse button.
    Middle,
    /// Raw `GHOSTTY_MOUSE_BUTTON_*` code for buttons not in this enum; a code
    /// outside the C enum is sent as `GHOSTTY_MOUSE_BUTTON_UNKNOWN`.
    Raw(i32),
}

impl MouseButton {
    /// Convert to the FFI constant.
    fn to_ffi(self) -> i32 {
        match self {
            MouseButton::Left => ffi::GHOSTTY_MOUSE_BUTTON_LEFT,
            MouseButton::Right => ffi::GHOSTTY_MOUSE_BUTTON_RIGHT,
            MouseButton::Middle => ffi::GHOSTTY_MOUSE_BUTTON_MIDDLE,
            MouseButton::Raw(code) => code,
        }
    }
}

/// Mouse action type.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MouseAction {
    /// Button press.
    Press,
    /// Button release.
    Release,
    /// Mouse motion.
    Motion,
}

impl MouseAction {
    /// Convert to the FFI constant.
    fn to_ffi(self) -> i32 {
        match self {
            MouseAction::Press => ffi::GHOSTTY_MOUSE_ACTION_PRESS,
            MouseAction::Release => ffi::GHOSTTY_MOUSE_ACTION_RELEASE,
            MouseAction::Motion => ffi::GHOSTTY_MOUSE_ACTION_MOTION,
        }
    }
}

/// Encodes mouse events into terminal byte sequences.
///
/// Create with [`MouseEncoder::new()`], sync from a terminal with
/// [`MouseEncoder::sync_from_terminal()`], then encode events.
pub struct MouseEncoder {
    encoder: ffi::GhosttyMouseEncoder,
    event: ffi::GhosttyMouseEvent,
}

impl MouseEncoder {
    /// Create a new mouse encoder.
    pub fn new() -> Result<Self, VtError> {
        let encoder = ffi::mouse_encoder_new()
            .map_err(|rc| VtError::InitFailed("ghostty_mouse_encoder_new", rc))?;
        let event = match ffi::mouse_event_new() {
            Ok(event) => event,
            Err(rc) => {
                ffi::mouse_encoder_free(encoder);
                return Err(VtError::InitFailed("ghostty_mouse_event_new", rc));
            }
        };
        Ok(MouseEncoder { encoder, event })
    }

    /// Sync encoder options from a terminal's current mode state.
    pub fn sync_from_terminal(&mut self, terminal: &Terminal) {
        ffi::mouse_encoder_set_from_terminal(self.encoder, terminal.raw_handle());
    }

    /// Set the size context for coordinate encoding.
    pub fn set_size(
        &mut self,
        screen_width: u32,
        screen_height: u32,
        cell_width: u32,
        cell_height: u32,
    ) {
        let mut size = ffi::GhosttyMouseEncoderSize::init_sized();
        size.screen_width = screen_width;
        size.screen_height = screen_height;
        size.cell_width = cell_width;
        size.cell_height = cell_height;
        ffi::mouse_encoder_set_size(self.encoder, &size);
    }

    /// Sets whether any mouse button is held. Under motion tracking (1002,
    /// 1003) a motion outside the screen is reported only while one is, so
    /// a drag can leave the pane; it stays set until changed, across
    /// [`Self::sync_from_terminal`].
    pub fn set_any_button_pressed(&mut self, pressed: bool) {
        ffi::mouse_encoder_set_any_button_pressed(self.encoder, pressed);
    }

    /// Turns motion deduplication on or off (off by default). While on, a
    /// motion into the cell of the previous reported one encodes to nothing,
    /// until [`Self::reset`].
    pub fn set_track_last_cell(&mut self, enabled: bool) {
        ffi::mouse_encoder_set_track_last_cell(self.encoder, enabled);
    }

    /// Encode a mouse event into a byte sequence.
    ///
    /// Returns the encoded bytes, or an empty vec if no output is generated.
    pub fn encode(
        &mut self,
        action: MouseAction,
        button: Option<MouseButton>,
        x_px: f32,
        y_px: f32,
        modifiers: Modifiers,
    ) -> Result<Vec<u8>, VtError> {
        self.set_action(action);
        self.set_button(button);
        self.set_mods(modifiers.to_ffi());
        self.set_position(x_px, y_px);

        let mut buf = [0u8; 128];
        let written = self.encode_into(&mut buf)?;
        Ok(buf[..written].to_vec())
    }

    /// Sets the event's action; the event's other fields keep their values.
    pub fn set_action(&mut self, action: MouseAction) {
        ffi::mouse_event_set_action(self.event, action.to_ffi());
    }

    /// Sets the event's button, or clears it (`None`).
    pub fn set_button(&mut self, button: Option<MouseButton>) {
        ffi::mouse_event_set_button(self.event, button.map(MouseButton::to_ffi));
    }

    /// Sets the event's modifiers, as `GHOSTTY_MODS_*` bits.
    pub fn set_mods(&mut self, mods: ffi::GhosttyMods) {
        ffi::mouse_event_set_mods(self.event, mods);
    }

    /// Sets the event's position, in surface pixels.
    pub fn set_position(&mut self, x_px: f32, y_px: f32) {
        ffi::mouse_event_set_position(self.event, x_px, y_px);
    }

    /// Encodes the event as its setters left it into `buf`; returns the
    /// length written.
    pub fn encode_into(&mut self, buf: &mut [u8]) -> Result<usize, VtError> {
        match ffi::mouse_encoder_encode(self.encoder, self.event, buf) {
            (ffi::GHOSTTY_SUCCESS, written) => Ok(written),
            (rc, _) => Err(VtError::EncodeFailed("mouse_encoder_encode", rc)),
        }
    }

    /// Reset the encoder's internal state (clears motion deduplication).
    pub fn reset(&mut self) {
        ffi::mouse_encoder_reset(self.encoder);
    }
}

impl Drop for MouseEncoder {
    fn drop(&mut self) {
        ffi::mouse_event_free(self.event);
        ffi::mouse_encoder_free(self.encoder);
    }
}

// ---------------------------------------------------------------------------
// Focus encoding
// ---------------------------------------------------------------------------

/// Encode a focus gained/lost event into a terminal byte sequence.
///
/// Returns the CSI I (gained) or CSI O (lost) sequence.
pub fn encode_focus(gained: bool) -> Result<Vec<u8>, VtError> {
    let event = if gained {
        ffi::GHOSTTY_FOCUS_GAINED
    } else {
        ffi::GHOSTTY_FOCUS_LOST
    };

    let mut buf = [0u8; 8];
    let (rc, written) = ffi::focus_encode(event, &mut buf);

    if rc == ffi::GHOSTTY_SUCCESS {
        Ok(buf[..written].to_vec())
    } else {
        Err(VtError::EncodeFailed("ghostty_focus_encode", rc))
    }
}
