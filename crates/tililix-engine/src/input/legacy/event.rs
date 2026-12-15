//! The key event, the terminal state the encoder reads, and the encoder's limits.

use super::key::{Key, KeyAction};
use crate::input::{KeyText, KittyFlags, Mods};

/// Longest key text the encoder accepts, in bytes (about 42 CJK characters).
pub const MAX_KEY_TEXT: usize = 128;

/// Upper bound on the bytes one key event encodes to: the Kitty path's worst case plus margin.
pub const KEY_OUT_MAX: usize = 576;

/// One key press, repeat or release as the toolkit reports it.
///
/// Immutable input: set fields with struct update syntax from [`KeyEvent::new`].
#[derive(Clone, Copy, Debug)]
pub struct KeyEvent<'a> {
    /// The physical key.
    pub key: Key,
    /// Press, repeat or release.
    pub action: KeyAction,
    /// Modifiers held, lock and side bits included; bits 10 to 15 cannot exist.
    pub mods: Mods,
    /// Modifiers the toolkit consumed to produce `text`; meaningless when `text` is empty.
    pub consumed_mods: Mods,
    /// Committed text; always [`KeyText::EMPTY`] while `composing` (the host keeps the
    /// preedit for the input-method UI and never classifies it).
    pub text: KeyText<'a>,
    /// The key's character without shift; `None` when unknown. A control scalar is read as `None`.
    pub unshifted: Option<char>,
    /// The event belongs to an input-method composition in progress.
    pub composing: bool,
}

impl KeyEvent<'_> {
    /// A press of `key` with no modifiers and no text.
    pub const fn new(key: Key) -> KeyEvent<'static> {
        KeyEvent {
            key,
            action: KeyAction::Press,
            mods: Mods::from_bits_truncate(0),
            consumed_mods: Mods::from_bits_truncate(0),
            text: KeyText::EMPTY,
            unshifted: None,
            composing: false,
        }
    }
}

/// What the terminal state tells the key encoder; copied out under the terminal lock.
///
/// No `Default`: a silent all-off value is a configuration no terminal runs. Use a named
/// constant, or build every field.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct KeyModes {
    /// DECCKM (mode 1): cursor keys send SS3 instead of CSI.
    pub cursor_keys_application: bool,
    /// DECKPAM (mode 66): the keypad sends application sequences.
    pub keypad_application: bool,
    /// DECBKM (mode 67): Backspace sends 0x08 instead of 0x7F.
    pub backarrow_sends_bs: bool,
    /// Mode 1035: keep the keypad in numeric mode whatever mode 66 says.
    pub ignore_keypad_with_numlock: bool,
    /// Mode 1036: Alt prefixes the text or the unshifted character with ESC.
    pub alt_sends_escape_prefix: bool,
    /// xterm modifyOtherKeys state 2 (`CSI > 4 ; 2 m`); state 1 acts as off.
    pub modify_other_keys_2: bool,
    /// The active Kitty keyboard flags; any flag selects the Kitty path.
    pub kitty: KittyFlags,
}

impl KeyModes {
    /// Everything off: libghostty's `Options.default`, for tests that name it.
    pub const ALL_OFF: KeyModes = KeyModes {
        cursor_keys_application: false,
        keypad_application: false,
        backarrow_sends_bs: false,
        ignore_keypad_with_numlock: false,
        alt_sends_escape_prefix: false,
        modify_other_keys_2: false,
        kitty: KittyFlags::DISABLED,
    };

    /// A freshly reset terminal: modes 1035 and 1036 on, everything else off.
    pub const TERMINAL_DEFAULT: KeyModes = KeyModes {
        ignore_keypad_with_numlock: true,
        alt_sends_escape_prefix: true,
        ..KeyModes::ALL_OFF
    };
}

/// Why [`encode_key`](super::encode_key) refused an event.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum KeyError {
    /// A press or repeat, not composing, carried more than [`MAX_KEY_TEXT`] bytes of text.
    /// No bytes were produced.
    TextTooLong,
}

/// The four modifiers that select a binding; locks and side bits dropped.
pub(crate) const fn binding_mods(mods: Mods) -> Mods {
    Mods::from_bits_truncate(mods.bits() & 0x000F)
}
