//! Keybind types and default binding table.
//!
//! Provides the core data structures for mapping key combinations to named
//! actions, along with a pre-populated default table matching Tilix-style
//! shortcuts. The resolver is GTK-agnostic — the GTK layer translates
//! platform key events into [`KeyCombo`] values and feeds them here.

use std::collections::HashMap;
use std::ops::{BitAnd, BitOr};

// ---------------------------------------------------------------------------
// KeyModifiers
// ---------------------------------------------------------------------------

/// Bitflag set of modifier keys held during a key press.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct KeyModifiers(u8);

impl KeyModifiers {
    /// No modifiers held.
    pub const NONE: Self = Self(0);
    /// Ctrl key.
    pub const CTRL: Self = Self(1);
    /// Shift key.
    pub const SHIFT: Self = Self(2);
    /// Alt (Meta) key.
    pub const ALT: Self = Self(4);
    /// Super (Logo / Windows) key.
    pub const SUPER: Self = Self(8);

    /// Returns `true` when the given modifier bit(s) are set.
    pub fn contains(self, other: Self) -> bool {
        self.0 & other.0 == other.0
    }
}

impl Default for KeyModifiers {
    fn default() -> Self {
        Self::NONE
    }
}

impl BitOr for KeyModifiers {
    type Output = Self;

    fn bitor(self, rhs: Self) -> Self {
        Self(self.0 | rhs.0)
    }
}

impl BitAnd for KeyModifiers {
    type Output = Self;

    fn bitand(self, rhs: Self) -> Self {
        Self(self.0 & rhs.0)
    }
}

// ---------------------------------------------------------------------------
// NamedKey
// ---------------------------------------------------------------------------

/// Well-known non-character keys that can appear in keybindings.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum NamedKey {
    /// Tab key.
    Tab,
    /// ISO Left Tab (Shift+Tab on most keyboards).
    IsoLeftTab,
    /// Escape key.
    Escape,
    /// Return / Enter key.
    Return,
    /// Backspace key.
    Backspace,
    /// Delete key.
    Delete,
    /// Insert key.
    Insert,
    /// Home key.
    Home,
    /// End key.
    End,
    /// Page Up key.
    PageUp,
    /// Page Down key.
    PageDown,
    /// Up arrow key.
    Up,
    /// Down arrow key.
    Down,
    /// Left arrow key.
    Left,
    /// Right arrow key.
    Right,
    /// Function key F1.
    F1,
    /// Function key F2.
    F2,
    /// Function key F3.
    F3,
    /// Function key F4.
    F4,
    /// Function key F5.
    F5,
    /// Function key F6.
    F6,
    /// Function key F7.
    F7,
    /// Function key F8.
    F8,
    /// Function key F9.
    F9,
    /// Function key F10.
    F10,
    /// Function key F11.
    F11,
    /// Function key F12.
    F12,
}

// ---------------------------------------------------------------------------
// Key
// ---------------------------------------------------------------------------

/// A single logical key — either a printable character or a named special key.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Key {
    /// A Unicode character key (always lowercase; Shift is tracked in modifiers).
    Char(char),
    /// A non-character key (arrows, function keys, etc.).
    Named(NamedKey),
}

// ---------------------------------------------------------------------------
// KeyCombo
// ---------------------------------------------------------------------------

/// A fully-qualified key combination: one [`Key`] plus zero or more modifiers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct KeyCombo {
    /// The base key.
    pub key: Key,
    /// Modifier flags held during the press.
    pub mods: KeyModifiers,
}

// ---------------------------------------------------------------------------
// ConsumptionMode
// ---------------------------------------------------------------------------

/// Whether a keybinding consumes the key event or merely acts on it.
///
/// *Consumed* events are never forwarded to the terminal.
/// *Performable* events trigger the action but the key event is still
/// forwarded (useful for copy — the selection is already available, and
/// some terminals react to Ctrl+Shift+C themselves).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConsumptionMode {
    /// The key event is swallowed — not forwarded to the terminal.
    Consumed,
    /// The action runs but the key event is still forwarded.
    Performable,
}

// ---------------------------------------------------------------------------
// BoundAction
// ---------------------------------------------------------------------------

/// An action associated with a keybinding, plus its consumption mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BoundAction {
    /// Dot-separated action name (e.g. `"terminal.copy"`).
    pub action: &'static str,
    /// Whether the key event is consumed after dispatching this action.
    pub mode: ConsumptionMode,
}

// ---------------------------------------------------------------------------
// KeybindTable
// ---------------------------------------------------------------------------

/// A mapping from key combinations to actions.
///
/// Lookup is O(1) via [`HashMap`]. The table is built once at startup via
/// [`KeybindTable::defaults`] and can be customised per-user with [`bind`]
/// and [`unbind`].
///
/// [`bind`]: KeybindTable::bind
/// [`unbind`]: KeybindTable::unbind
pub struct KeybindTable {
    bindings: HashMap<KeyCombo, BoundAction>,
}

impl KeybindTable {
    /// Creates an empty keybind table.
    pub fn new() -> Self {
        Self {
            bindings: HashMap::new(),
        }
    }

    /// Inserts or replaces a binding for the given key combination.
    pub fn bind(&mut self, combo: KeyCombo, action: &'static str, mode: ConsumptionMode) {
        self.bindings.insert(combo, BoundAction { action, mode });
    }

    /// Removes the binding for `combo`, if any.
    pub fn unbind(&mut self, combo: &KeyCombo) {
        self.bindings.remove(combo);
    }

    /// Looks up the action bound to `combo`, returning `None` if unbound.
    pub fn lookup(&self, combo: &KeyCombo) -> Option<&BoundAction> {
        self.bindings.get(combo)
    }

    /// Iterates over all `(combo, action)` pairs in the table.
    pub fn iter(&self) -> impl Iterator<Item = (&KeyCombo, &BoundAction)> {
        self.bindings.iter()
    }

    /// Builds the default keybind table with Tilix-style shortcuts.
    pub fn defaults() -> Self {
        let mut table = Self::new();

        let consumed = ConsumptionMode::Consumed;
        let performable = ConsumptionMode::Performable;

        // -- Terminal -----------------------------------------------------------
        table.bind(
            KeyCombo {
                key: Key::Char('c'),
                mods: KeyModifiers::CTRL | KeyModifiers::SHIFT,
            },
            "terminal.copy",
            performable,
        );
        table.bind(
            KeyCombo {
                key: Key::Char('v'),
                mods: KeyModifiers::CTRL | KeyModifiers::SHIFT,
            },
            "terminal.paste",
            consumed,
        );
        table.bind(
            KeyCombo {
                key: Key::Char('w'),
                mods: KeyModifiers::CTRL | KeyModifiers::SHIFT,
            },
            "terminal.close",
            consumed,
        );

        // -- Session (split / focus / resize) -----------------------------------
        table.bind(
            KeyCombo {
                key: Key::Char('r'),
                mods: KeyModifiers::CTRL | KeyModifiers::ALT,
            },
            "session.add-right",
            consumed,
        );
        table.bind(
            KeyCombo {
                key: Key::Char('d'),
                mods: KeyModifiers::CTRL | KeyModifiers::ALT,
            },
            "session.add-down",
            consumed,
        );
        table.bind(
            KeyCombo {
                key: Key::Char('a'),
                mods: KeyModifiers::CTRL | KeyModifiers::ALT,
            },
            "session.add-auto",
            consumed,
        );

        // Focus navigation (Alt + arrow)
        table.bind(
            KeyCombo {
                key: Key::Named(NamedKey::Up),
                mods: KeyModifiers::ALT,
            },
            "session.focus-up",
            consumed,
        );
        table.bind(
            KeyCombo {
                key: Key::Named(NamedKey::Down),
                mods: KeyModifiers::ALT,
            },
            "session.focus-down",
            consumed,
        );
        table.bind(
            KeyCombo {
                key: Key::Named(NamedKey::Left),
                mods: KeyModifiers::ALT,
            },
            "session.focus-left",
            consumed,
        );
        table.bind(
            KeyCombo {
                key: Key::Named(NamedKey::Right),
                mods: KeyModifiers::ALT,
            },
            "session.focus-right",
            consumed,
        );

        // Resize (Shift+Alt + arrow)
        table.bind(
            KeyCombo {
                key: Key::Named(NamedKey::Up),
                mods: KeyModifiers::SHIFT | KeyModifiers::ALT,
            },
            "session.resize-terminal-up",
            consumed,
        );
        table.bind(
            KeyCombo {
                key: Key::Named(NamedKey::Down),
                mods: KeyModifiers::SHIFT | KeyModifiers::ALT,
            },
            "session.resize-terminal-down",
            consumed,
        );
        table.bind(
            KeyCombo {
                key: Key::Named(NamedKey::Left),
                mods: KeyModifiers::SHIFT | KeyModifiers::ALT,
            },
            "session.resize-terminal-left",
            consumed,
        );
        table.bind(
            KeyCombo {
                key: Key::Named(NamedKey::Right),
                mods: KeyModifiers::SHIFT | KeyModifiers::ALT,
            },
            "session.resize-terminal-right",
            consumed,
        );

        // -- Window / session management ----------------------------------------
        table.bind(
            KeyCombo {
                key: Key::Char('t'),
                mods: KeyModifiers::CTRL | KeyModifiers::SHIFT,
            },
            "win.new-session",
            consumed,
        );
        table.bind(
            KeyCombo {
                key: Key::Char('q'),
                mods: KeyModifiers::CTRL | KeyModifiers::SHIFT,
            },
            "win.close-session",
            consumed,
        );
        table.bind(
            KeyCombo {
                key: Key::Named(NamedKey::F12),
                mods: KeyModifiers::NONE,
            },
            "win.toggle-overview",
            consumed,
        );
        table.bind(
            KeyCombo {
                key: Key::Named(NamedKey::Tab),
                mods: KeyModifiers::CTRL,
            },
            "win.next-session",
            consumed,
        );
        table.bind(
            KeyCombo {
                key: Key::Named(NamedKey::IsoLeftTab),
                mods: KeyModifiers::CTRL | KeyModifiers::SHIFT,
            },
            "win.prev-session",
            consumed,
        );
        table.bind(
            KeyCombo {
                key: Key::Named(NamedKey::PageUp),
                mods: KeyModifiers::CTRL,
            },
            "win.prev-session",
            consumed,
        );
        table.bind(
            KeyCombo {
                key: Key::Named(NamedKey::PageDown),
                mods: KeyModifiers::CTRL,
            },
            "win.next-session",
            consumed,
        );
        table.bind(
            KeyCombo {
                key: Key::Named(NamedKey::Home),
                mods: KeyModifiers::CTRL,
            },
            "win.first-session",
            consumed,
        );
        table.bind(
            KeyCombo {
                key: Key::Named(NamedKey::End),
                mods: KeyModifiers::CTRL,
            },
            "win.last-session",
            consumed,
        );

        // Alt+1..9 → win.switch-session-N
        for digit in 1u8..=9 {
            let ch = char::from(b'0' + digit);
            let action: &'static str = match digit {
                1 => "win.switch-session-1",
                2 => "win.switch-session-2",
                3 => "win.switch-session-3",
                4 => "win.switch-session-4",
                5 => "win.switch-session-5",
                6 => "win.switch-session-6",
                7 => "win.switch-session-7",
                8 => "win.switch-session-8",
                9 => "win.switch-session-9",
                _ => unreachable!(),
            };
            table.bind(
                KeyCombo {
                    key: Key::Char(ch),
                    mods: KeyModifiers::ALT,
                },
                action,
                consumed,
            );
        }

        table
    }
}

impl Default for KeybindTable {
    fn default() -> Self {
        Self::new()
    }
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_contains_expected_count() {
        let table = KeybindTable::defaults();
        // 3 terminal + 3 session-split + 4 focus + 4 resize
        // + 2 new/close-session + 1 overview + 2 next/prev-tab
        // + 2 pageup/pagedown + 2 home/end + 9 alt-digit = 32
        // At least 33 to account for duplicates (Ctrl+Tab & Ctrl+PageDown both
        // map to win.next-session but are separate combos).
        // 3 terminal + 3 session-split + 4 focus + 4 resize
        // + 3 win-mgmt + 6 tab-nav + 9 alt-digit = 32
        assert!(
            table.bindings.len() >= 32,
            "expected at least 32 default bindings, got {}",
            table.bindings.len()
        );
    }

    #[test]
    fn lookup_returns_bound_action() {
        let table = KeybindTable::defaults();
        let combo = KeyCombo {
            key: Key::Char('r'),
            mods: KeyModifiers::CTRL | KeyModifiers::ALT,
        };
        let bound = table.lookup(&combo).expect("Ctrl+Alt+R should be bound");
        assert_eq!(bound.action, "session.add-right");
        assert_eq!(bound.mode, ConsumptionMode::Consumed);
    }

    #[test]
    fn lookup_returns_none_for_unbound() {
        let table = KeybindTable::defaults();
        let combo = KeyCombo {
            key: Key::Char('h'),
            mods: KeyModifiers::CTRL | KeyModifiers::SHIFT,
        };
        assert!(
            table.lookup(&combo).is_none(),
            "Ctrl+Shift+H should not be bound by default"
        );
    }

    #[test]
    fn copy_is_performable() {
        let table = KeybindTable::defaults();
        let combo = KeyCombo {
            key: Key::Char('c'),
            mods: KeyModifiers::CTRL | KeyModifiers::SHIFT,
        };
        let bound = table.lookup(&combo).expect("Ctrl+Shift+C should be bound");
        assert_eq!(bound.action, "terminal.copy");
        assert_eq!(bound.mode, ConsumptionMode::Performable);
    }

    #[test]
    fn bind_overwrites_existing() {
        let mut table = KeybindTable::defaults();
        let combo = KeyCombo {
            key: Key::Char('r'),
            mods: KeyModifiers::CTRL | KeyModifiers::ALT,
        };
        table.bind(combo, "custom.action", ConsumptionMode::Performable);
        let bound = table.lookup(&combo).expect("combo should still be bound");
        assert_eq!(bound.action, "custom.action");
        assert_eq!(bound.mode, ConsumptionMode::Performable);
    }

    #[test]
    fn unbind_removes_binding() {
        let mut table = KeybindTable::defaults();
        let combo = KeyCombo {
            key: Key::Char('r'),
            mods: KeyModifiers::CTRL | KeyModifiers::ALT,
        };
        assert!(table.lookup(&combo).is_some());
        table.unbind(&combo);
        assert!(
            table.lookup(&combo).is_none(),
            "Ctrl+Alt+R should be unbound after unbind()"
        );
    }

    #[test]
    fn key_combo_equality_is_exact() {
        let a = KeyCombo {
            key: Key::Char('r'),
            mods: KeyModifiers::CTRL | KeyModifiers::ALT,
        };
        let same = KeyCombo {
            key: Key::Char('r'),
            mods: KeyModifiers::CTRL | KeyModifiers::ALT,
        };
        let different_mods = KeyCombo {
            key: Key::Char('r'),
            mods: KeyModifiers::CTRL | KeyModifiers::SHIFT,
        };
        assert_eq!(a, same);
        assert_ne!(a, different_mods);
    }

    #[test]
    fn alt_digit_bindings_exist() {
        let table = KeybindTable::defaults();
        for digit in 1u8..=9 {
            let ch = char::from(b'0' + digit);
            let combo = KeyCombo {
                key: Key::Char(ch),
                mods: KeyModifiers::ALT,
            };
            let expected_action = match digit {
                1 => "win.switch-session-1",
                2 => "win.switch-session-2",
                3 => "win.switch-session-3",
                4 => "win.switch-session-4",
                5 => "win.switch-session-5",
                6 => "win.switch-session-6",
                7 => "win.switch-session-7",
                8 => "win.switch-session-8",
                9 => "win.switch-session-9",
                _ => unreachable!(),
            };
            let bound = table
                .lookup(&combo)
                .unwrap_or_else(|| panic!("Alt+{digit} should be bound"));
            assert_eq!(bound.action, expected_action, "Alt+{digit} action mismatch");
            assert_eq!(bound.mode, ConsumptionMode::Consumed);
        }
    }
}
