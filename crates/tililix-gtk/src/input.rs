//! Keyboard and mouse input: GDK events in, PTY bytes out, through the engine's encoders.
//!
//! The terminal's modes still come from libghostty (`probe`) until the engine owns the
//! terminal; only the encoding is the engine's. Typed text reaches the key encoder only through
//! `classify_typed_text`; text that holds a newline, carriage return or Tab is handed back as
//! `KeyOutcome::Paste` for the widget's paste policy.

#[cfg(test)]
mod differential;
mod keymap;
mod probe;
#[cfg(any(test, feature = "input-shadow"))]
mod reference;
#[cfg(any(test, feature = "input-shadow"))]
mod reviewed;
#[cfg(feature = "input-shadow")]
mod shadow;
#[cfg(test)]
mod tests;
mod text_flow;

use std::collections::HashSet;

use gtk4::gdk;
use tililix_engine::input::{
    alternate_scroll, classify_typed_text, encode_key, encode_mouse, KeyAction, KeyError, KeyEvent,
    KeyText, Mods, MouseButton, MouseEvent, MouseGeometry, MouseKind, MouseState, TypedText,
};
use tililix_vt::{MouseAction, Terminal};

use probe::ModeProbe;
pub(crate) use text_flow::{commit_route, CommitRoute};

/// Result of encoding a scroll wheel event.
#[derive(Debug, PartialEq, Eq)]
pub enum ScrollAction {
    /// Write these bytes to the PTY (mouse tracking is active).
    WriteBytes(Vec<u8>),
    /// Scroll the viewport by this many rows (no mouse tracking).
    ScrollViewport(isize),
}

/// What a key event amounts to.
#[derive(Debug, PartialEq, Eq)]
pub enum KeyOutcome {
    /// Write these bytes.
    Bytes(Vec<u8>),
    /// The typed text holds a newline, carriage return or Tab: this original text goes through
    /// the paste policy instead of the encoder.
    Paste(String),
    /// The encoder sends nothing for this event.
    Nothing,
}

/// Encodes GDK key and mouse events into PTY bytes. Owns the held-key set, the mouse state and
/// the mode probe.
pub struct GhosttyInput {
    /// Hardware keycodes currently down, to tell a repeat from a press.
    pressed_keys: HashSet<u32>,
    /// The held buttons; motion reports the lowest one. The wheel never counts.
    mouse: MouseState,
    probe: ModeProbe,
    #[cfg(feature = "input-shadow")]
    shadow: shadow::Shadow,
}

impl Default for GhosttyInput {
    fn default() -> Self {
        Self::new()
    }
}

impl GhosttyInput {
    /// Creates the input object, with its probe encoders.
    pub fn new() -> Self {
        Self {
            pressed_keys: HashSet::new(),
            mouse: MouseState::new(),
            probe: ModeProbe::new(),
            #[cfg(feature = "input-shadow")]
            shadow: shadow::Shadow::new(),
        }
    }

    /// Encode a key-pressed event.
    ///
    /// `commit` is the text the input method committed for this key; empty means the keyval's
    /// own character. `composing` says a composition is in progress: such an event carries no
    /// text and sends nothing for it. Reads `terminal`'s modes during the call, so call it
    /// inside `with_terminal`.
    pub fn encode_key_press(
        &mut self,
        keyval: gdk::Key,
        keycode: u32,
        state: gdk::ModifierType,
        commit: &str,
        composing: bool,
        terminal: &Terminal,
    ) -> KeyOutcome {
        let is_repeat = !self.pressed_keys.insert(keycode);
        let action = if is_repeat {
            KeyAction::Repeat
        } else {
            KeyAction::Press
        };
        let text = if commit.is_empty() {
            keymap::keyval_text(keyval)
        } else {
            Some(commit.to_owned())
        };
        let outcome = self.encode_key_inner(
            keyval,
            keycode,
            state,
            terminal,
            action,
            text.as_deref(),
            composing,
        );
        #[cfg(feature = "input-shadow")]
        self.shadow.key_press(
            &outcome, keyval, keycode, state, commit, composing, terminal,
        );
        outcome
    }

    /// Encode a key-released event. Only produces output when the Kitty protocol asks for
    /// release events. Reads `terminal`'s modes during the call.
    pub fn encode_key_release(
        &mut self,
        keyval: gdk::Key,
        keycode: u32,
        state: gdk::ModifierType,
        composing: bool,
        terminal: &Terminal,
    ) -> Option<Vec<u8>> {
        self.pressed_keys.remove(&keycode);
        let outcome = self.encode_key_inner(
            keyval,
            keycode,
            state,
            terminal,
            KeyAction::Release,
            None,
            composing,
        );
        let bytes = match outcome {
            KeyOutcome::Bytes(bytes) => Some(bytes),
            KeyOutcome::Paste(_) | KeyOutcome::Nothing => None,
        };
        #[cfg(feature = "input-shadow")]
        self.shadow
            .key_release(&bytes, keyval, keycode, state, composing, terminal);
        bytes
    }

    /// Encode a scroll wheel event.
    ///
    /// When the program tracks the mouse the step is a wheel-button press and release; if that
    /// reports nothing, or nothing is tracked, the caller scrolls the viewport by the returned
    /// rows. Reads `terminal`'s modes during the call.
    #[allow(clippy::too_many_arguments)]
    pub fn encode_scroll(
        &mut self,
        dy: f64,
        position: (f64, f64),
        modifier: gdk::ModifierType,
        terminal: &Terminal,
        mouse_tracking: bool,
        screen_size: (u32, u32),
        cell_size: (u32, u32),
    ) -> ScrollAction {
        let rows = if dy < 0.0 { -3 } else { 3 };
        let button = if dy < 0.0 {
            MouseButton::Four
        } else {
            MouseButton::Five
        };
        let mut bytes = Vec::new();
        if mouse_tracking {
            for kind in [MouseKind::Press(button), MouseKind::Release(button)] {
                bytes.extend(
                    self.mouse_report(kind, position, modifier, terminal, screen_size, cell_size)
                        .unwrap_or_default(),
                );
            }
        }
        let action = if bytes.is_empty() {
            ScrollAction::ScrollViewport(rows)
        } else {
            ScrollAction::WriteBytes(bytes)
        };
        #[cfg(feature = "input-shadow")]
        self.shadow.scroll(
            &action,
            dy,
            position,
            modifier,
            terminal,
            mouse_tracking,
            screen_size,
            cell_size,
        );
        action
    }

    /// Encode a mouse button press or release, which also marks the button held or released
    /// for later motion reports. `None` when the encoder produces no output. Reads
    /// `terminal`'s modes during the call.
    #[allow(clippy::too_many_arguments)]
    pub fn encode_mouse_button(
        &mut self,
        gdk_button: u32,
        action: MouseAction,
        position: (f64, f64),
        modifier: gdk::ModifierType,
        terminal: &Terminal,
        screen_size: (u32, u32),
        cell_size: (u32, u32),
    ) -> Option<Vec<u8>> {
        let button = keymap::button_from_gdk(gdk_button);
        let kind = match action {
            MouseAction::Press => MouseKind::Press(button),
            MouseAction::Release => MouseKind::Release(button),
            MouseAction::Motion => MouseKind::Motion(Some(button)),
        };
        let bytes = self.mouse_report(kind, position, modifier, terminal, screen_size, cell_size);
        #[cfg(feature = "input-shadow")]
        self.shadow.button(
            &bytes,
            gdk_button,
            action,
            position,
            modifier,
            terminal,
            screen_size,
            cell_size,
        );
        bytes
    }

    /// Marks `gdk_button` released without reporting it, for a release the program no longer
    /// tracks; a later motion must not report it held.
    pub fn forget_button(&mut self, gdk_button: u32) {
        self.mouse.forget(keymap::button_from_gdk(gdk_button));
        #[cfg(feature = "input-shadow")]
        self.shadow.forget(gdk_button);
    }

    /// Encode a mouse motion event, carrying the lowest button still held. `None` when nothing
    /// is reported: no motion tracking, button-event tracking with no button held, or a
    /// position off the screen with no button held. Reads `terminal`'s modes during the call.
    pub fn encode_mouse_motion(
        &mut self,
        position: (f64, f64),
        modifier: gdk::ModifierType,
        terminal: &Terminal,
        screen_size: (u32, u32),
        cell_size: (u32, u32),
    ) -> Option<Vec<u8>> {
        let kind = MouseKind::Motion(self.mouse.lowest_held());
        let bytes = self.mouse_report(kind, position, modifier, terminal, screen_size, cell_size);
        #[cfg(feature = "input-shadow")]
        self.shadow
            .motion(&bytes, position, modifier, terminal, screen_size, cell_size);
        bytes
    }

    /// The cursor keys a wheel turn of `lines` (negative is up) becomes under alternate scroll;
    /// `None` when the wheel should scroll the viewport or go to the program. At most 64 keys.
    pub fn alternate_scroll_keys(&mut self, lines: isize, terminal: &Terminal) -> Option<Vec<u8>> {
        let modes = self.probe.alt_scroll_modes(terminal);
        let lines = i32::try_from(lines).unwrap_or(if lines < 0 { i32::MIN } else { i32::MAX });
        alternate_scroll(lines, modes).map(|keys| keys.as_slice().to_vec())
    }

    /// Encodes one key event; `text` is `None` for releases.
    #[allow(clippy::too_many_arguments)]
    fn encode_key_inner(
        &mut self,
        keyval: gdk::Key,
        keycode: u32,
        state: gdk::ModifierType,
        terminal: &Terminal,
        action: KeyAction,
        text: Option<&str>,
        composing: bool,
    ) -> KeyOutcome {
        let modes = self.probe.key_modes(terminal);
        let mods = keymap::mods_from_gdk(state, keycode);
        let unshifted = keymap::unshifted_char(keyval);
        // Only a live press or repeat carries text, and a composing event never does: the
        // preedit belongs to the input method's UI, not to the program.
        let live = matches!(action, KeyAction::Press | KeyAction::Repeat) && !composing;
        let typed = text
            .filter(|t| live && !t.is_empty())
            .map(classify_typed_text);
        let key_text = match &typed {
            None => KeyText::EMPTY,
            Some(TypedText::Paste) => {
                return KeyOutcome::Paste(text.unwrap_or_default().to_owned());
            }
            Some(clean) => clean.as_key_text().unwrap_or(KeyText::EMPTY),
        };
        let consumed_mods = if unshifted.is_some() && mods.contains(Mods::SHIFT) {
            Mods::SHIFT
        } else {
            Mods::default()
        };
        let event = KeyEvent {
            key: keymap::key_from_gdk(keyval, keycode),
            action,
            mods,
            consumed_mods,
            text: key_text,
            unshifted,
            composing,
        };
        match encode_key(&event, &modes) {
            Ok(bytes) if bytes.is_empty() => KeyOutcome::Nothing,
            Ok(bytes) if text_flow::dropped_the_commit(&event, &modes, bytes.as_slice()) => {
                text_flow::long_text(&event, &modes)
            }
            Ok(bytes) => KeyOutcome::Bytes(bytes.as_slice().to_vec()),
            Err(KeyError::TextTooLong) => text_flow::long_text(&event, &modes),
        }
    }

    /// Encodes one pointer event. The motion-dedup cell is forgotten first: the libghostty path
    /// never deduplicated, and the switch keeps that.
    fn mouse_report(
        &mut self,
        kind: MouseKind,
        position: (f64, f64),
        modifier: gdk::ModifierType,
        terminal: &Terminal,
        screen_size: (u32, u32),
        cell_size: (u32, u32),
    ) -> Option<Vec<u8>> {
        let geometry = MouseGeometry::new(screen_size.0, screen_size.1, cell_size.0, cell_size.1)?;
        let modes = self.probe.mouse_modes(terminal);
        self.mouse.reset();
        let event = MouseEvent {
            kind,
            mods: keymap::mods_from_gdk(modifier, 0),
            x: position.0 as f32,
            y: position.1 as f32,
        };
        let bytes = encode_mouse(&event, modes, geometry, &mut self.mouse);
        (!bytes.is_empty()).then(|| bytes.as_slice().to_vec())
    }
}
