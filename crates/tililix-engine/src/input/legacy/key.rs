//! The W3C UI Events key set, in libghostty's order, and the key actions.

/// Whether a key went down, auto-repeated or came up.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[cfg_attr(kani, derive(kani::Arbitrary))]
pub enum KeyAction {
    /// The key went down.
    Press,
    /// The key auto-repeated while held; the legacy path treats it as a press.
    Repeat,
    /// The key came up; only the Kitty path ever answers it.
    Release,
}

/// Emits `Key` and `Key::ALL` from one list; a wrong count is a compile error.
macro_rules! keys {
    ($count:literal; $($name:ident),+ $(,)?) => {
        /// A physical key, named by its W3C UI Events code (`KeyA`, `ArrowUp`, `Numpad5`, ...).
        ///
        /// Variants run in libghostty's order, so `key as u16` is the key's `GHOSTTY_KEY_*`
        /// value. The conformance differential relies on that; hosts must not.
        #[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
        #[cfg_attr(kani, derive(kani::Arbitrary))]
        #[repr(u16)]
        #[allow(missing_docs, reason = "each variant is named by its W3C code")]
        pub enum Key {
            $($name),+
        }

        impl Key {
            /// Every key, in discriminant order.
            pub const ALL: [Key; $count] = [$(Key::$name),+];
        }
    };
}

keys! { 176;
    Unidentified, Backquote, Backslash, BracketLeft, BracketRight, Comma, Digit0, Digit1,
    Digit2, Digit3, Digit4, Digit5, Digit6, Digit7, Digit8, Digit9, Equal, IntlBackslash,
    IntlRo, IntlYen, KeyA, KeyB, KeyC, KeyD, KeyE, KeyF, KeyG, KeyH, KeyI, KeyJ, KeyK, KeyL,
    KeyM, KeyN, KeyO, KeyP, KeyQ, KeyR, KeyS, KeyT, KeyU, KeyV, KeyW, KeyX, KeyY, KeyZ, Minus,
    Period, Quote, Semicolon, Slash, AltLeft, AltRight, Backspace, CapsLock, ContextMenu,
    ControlLeft, ControlRight, Enter, MetaLeft, MetaRight, ShiftLeft, ShiftRight, Space, Tab,
    Convert, KanaMode, NonConvert, Delete, End, Help, Home, Insert, PageDown, PageUp,
    ArrowDown, ArrowLeft, ArrowRight, ArrowUp, NumLock, Numpad0, Numpad1, Numpad2, Numpad3,
    Numpad4, Numpad5, Numpad6, Numpad7, Numpad8, Numpad9, NumpadAdd, NumpadBackspace,
    NumpadClear, NumpadClearEntry, NumpadComma, NumpadDecimal, NumpadDivide, NumpadEnter,
    NumpadEqual, NumpadMemoryAdd, NumpadMemoryClear, NumpadMemoryRecall, NumpadMemoryStore,
    NumpadMemorySubtract, NumpadMultiply, NumpadParenLeft, NumpadParenRight, NumpadSubtract,
    NumpadSeparator, NumpadUp, NumpadDown, NumpadRight, NumpadLeft, NumpadBegin, NumpadHome,
    NumpadEnd, NumpadInsert, NumpadDelete, NumpadPageUp, NumpadPageDown, Escape, F1, F2, F3,
    F4, F5, F6, F7, F8, F9, F10, F11, F12, F13, F14, F15, F16, F17, F18, F19, F20, F21, F22,
    F23, F24, F25, Fn, FnLock, PrintScreen, ScrollLock, Pause, BrowserBack, BrowserFavorites,
    BrowserForward, BrowserHome, BrowserRefresh, BrowserSearch, BrowserStop, Eject, LaunchApp1,
    LaunchApp2, LaunchMail, MediaPlayPause, MediaSelect, MediaStop, MediaTrackNext,
    MediaTrackPrevious, Power, Sleep, AudioVolumeDown, AudioVolumeMute, AudioVolumeUp, WakeUp,
    Copy, Cut, Paste,
}

impl Key {
    /// The character this key types without modifiers, for the keys Ghostty maps (65 of them).
    ///
    /// `None` for every other key; `ctrl_seq` uses it for layouts whose text is not ASCII.
    pub const fn codepoint(self) -> Option<char> {
        Some(match self {
            Key::KeyA => 'a',
            Key::KeyB => 'b',
            Key::KeyC => 'c',
            Key::KeyD => 'd',
            Key::KeyE => 'e',
            Key::KeyF => 'f',
            Key::KeyG => 'g',
            Key::KeyH => 'h',
            Key::KeyI => 'i',
            Key::KeyJ => 'j',
            Key::KeyK => 'k',
            Key::KeyL => 'l',
            Key::KeyM => 'm',
            Key::KeyN => 'n',
            Key::KeyO => 'o',
            Key::KeyP => 'p',
            Key::KeyQ => 'q',
            Key::KeyR => 'r',
            Key::KeyS => 's',
            Key::KeyT => 't',
            Key::KeyU => 'u',
            Key::KeyV => 'v',
            Key::KeyW => 'w',
            Key::KeyX => 'x',
            Key::KeyY => 'y',
            Key::KeyZ => 'z',
            Key::Digit0 | Key::Numpad0 => '0',
            Key::Digit1 | Key::Numpad1 => '1',
            Key::Digit2 | Key::Numpad2 => '2',
            Key::Digit3 | Key::Numpad3 => '3',
            Key::Digit4 | Key::Numpad4 => '4',
            Key::Digit5 | Key::Numpad5 => '5',
            Key::Digit6 | Key::Numpad6 => '6',
            Key::Digit7 | Key::Numpad7 => '7',
            Key::Digit8 | Key::Numpad8 => '8',
            Key::Digit9 | Key::Numpad9 => '9',
            Key::Semicolon => ';',
            Key::Space => ' ',
            Key::Quote => '\'',
            Key::Comma => ',',
            Key::Backquote => '`',
            Key::Period | Key::NumpadDecimal => '.',
            Key::Slash | Key::NumpadDivide => '/',
            Key::Minus | Key::NumpadSubtract => '-',
            Key::Equal | Key::NumpadEqual => '=',
            Key::BracketLeft => '[',
            Key::BracketRight => ']',
            Key::Backslash => '\\',
            Key::Tab => '\t',
            Key::NumpadMultiply => '*',
            Key::NumpadAdd => '+',
            _ => return None,
        })
    }

    /// True for the eight shift, control, alt and meta keys (not Caps Lock or Fn).
    pub const fn is_modifier(self) -> bool {
        matches!(
            self,
            Key::ShiftLeft
                | Key::ShiftRight
                | Key::ControlLeft
                | Key::ControlRight
                | Key::AltLeft
                | Key::AltRight
                | Key::MetaLeft
                | Key::MetaRight
        )
    }

    /// True for every `Numpad*` key: the block `Numpad0..=NumpadPageDown` is contiguous.
    pub const fn is_keypad(self) -> bool {
        let code = self as u16;
        code >= Key::Numpad0 as u16 && code <= Key::NumpadPageDown as u16
    }
}
