//! Keybind types and default binding table.
//!
//! Provides the core data structures for mapping key combinations to named
//! actions, along with a pre-populated default table matching Tilix-style
//! shortcuts. The resolver is GTK-agnostic — the GTK layer translates
//! platform key events into [`KeyCombo`] values and feeds them here.

use std::collections::HashMap;
use std::ops::{BitAnd, BitOr};

use tililix_i18n::{pgettext_noop, Msg};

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

/// Old action names still accepted in `[keybindings]`, as `(old, new)`;
/// a config naming the old one binds the new one and gets a deprecation warning.
/// Each old name maps straight to its current name, never to another old one.
pub const RENAMED_ACTIONS: &[(&str, &str)] = &[
    ("session.toggle-zoom", "tab.toggle-maximize"),
    ("session.toggle-maximize", "tab.toggle-maximize"),
    ("session.add-right", "pane.split-right"),
    ("session.add-down", "pane.split-down"),
    ("session.add-auto", "pane.split-auto"),
    ("session.focus-up", "pane.focus-up"),
    ("session.focus-down", "pane.focus-down"),
    ("session.focus-left", "pane.focus-left"),
    ("session.focus-right", "pane.focus-right"),
    ("session.resize-terminal-up", "pane.resize-up"),
    ("session.resize-terminal-down", "pane.resize-down"),
    ("session.resize-terminal-left", "pane.resize-left"),
    ("session.resize-terminal-right", "pane.resize-right"),
    ("win.new-session", "win.new-tab"),
    ("win.close-session", "win.close-tab"),
    ("win.next-session", "win.next-tab"),
    ("win.prev-session", "win.prev-tab"),
    ("win.first-session", "win.first-tab"),
    ("win.last-session", "win.last-tab"),
    ("win.switch-session-1", "win.switch-tab-1"),
    ("win.switch-session-2", "win.switch-tab-2"),
    ("win.switch-session-3", "win.switch-tab-3"),
    ("win.switch-session-4", "win.switch-tab-4"),
    ("win.switch-session-5", "win.switch-tab-5"),
    ("win.switch-session-6", "win.switch-tab-6"),
    ("win.switch-session-7", "win.switch-tab-7"),
    ("win.switch-session-8", "win.switch-tab-8"),
    ("win.switch-session-9", "win.switch-tab-9"),
];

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

/// One part of a combo as a user reads it; see [`KeyCombo::display_parts`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DisplayPart {
    /// A single modifier flag (`KeyModifiers::CTRL`, `ALT`, `SHIFT` or `SUPER`).
    Modifier(KeyModifiers),
    /// The key itself.
    Key(Key),
}

impl KeyCombo {
    /// The combo as a user reads it: modifiers in the order Ctrl, Alt,
    /// Shift, Super, then the key, whatever order they were typed in.
    /// Empty for the `'\0'` sentinel, which names no key.
    pub fn display_parts(&self) -> Vec<DisplayPart> {
        if self.key == Key::Char('\0') {
            return Vec::new();
        }
        [
            KeyModifiers::CTRL,
            KeyModifiers::ALT,
            KeyModifiers::SHIFT,
            KeyModifiers::SUPER,
        ]
        .into_iter()
        .filter(|flag| self.mods.contains(*flag))
        .map(DisplayPart::Modifier)
        .chain(std::iter::once(DisplayPart::Key(self.key)))
        .collect()
    }

    /// Parse a keybinding combo string like `"ctrl+shift+c"`.
    ///
    /// Modifiers are case-insensitive and order-independent.
    /// Named keys are case-insensitive. An uppercase single character is
    /// normalized to lowercase with the Shift modifier added.
    ///
    /// Returns `None` if the string is empty, contains an unknown key name,
    /// or has a non-modifier token before the final position.
    pub fn from_config_str(s: &str) -> Option<Self> {
        let parts: Vec<&str> = s.split('+').collect();
        if parts.is_empty() {
            return None;
        }

        let mut mods = KeyModifiers::NONE;
        let mut key_part = None;

        for (i, part) in parts.iter().enumerate() {
            let lower = part.to_lowercase();
            match lower.as_str() {
                "ctrl" => mods = mods | KeyModifiers::CTRL,
                "shift" => mods = mods | KeyModifiers::SHIFT,
                "alt" => mods = mods | KeyModifiers::ALT,
                "super" => mods = mods | KeyModifiers::SUPER,
                _ => {
                    // Non-modifier tokens must appear at the end.
                    if i != parts.len() - 1 {
                        return None;
                    }
                    key_part = Some(*part);
                }
            }
        }

        let key_str = key_part?;
        let key = Self::parse_key_name(key_str)?;
        // Uphold the Key::Char invariant: always lowercase, Shift in modifiers.
        if let Key::Char(c) = key {
            if c.is_ascii_uppercase() {
                return Some(KeyCombo {
                    key: Key::Char(c.to_ascii_lowercase()),
                    mods: mods | KeyModifiers::SHIFT,
                });
            }
        }
        Some(KeyCombo { key, mods })
    }

    /// Format as a canonical combo string like `"ctrl+shift+c"`.
    ///
    /// Modifier order is always ctrl, shift, alt, super. Named keys use
    /// lowercase snake_case; single characters are emitted verbatim.
    pub fn to_config_str(&self) -> String {
        let mut result = String::new();
        if self.mods.contains(KeyModifiers::CTRL) {
            result.push_str("ctrl+");
        }
        if self.mods.contains(KeyModifiers::SHIFT) {
            result.push_str("shift+");
        }
        if self.mods.contains(KeyModifiers::ALT) {
            result.push_str("alt+");
        }
        if self.mods.contains(KeyModifiers::SUPER) {
            result.push_str("super+");
        }
        match self.key {
            Key::Char(' ') => result.push_str("space"),
            Key::Char('+') => result.push_str("plus"),
            Key::Char(c) => result.push(c),
            Key::Named(n) => result.push_str(Self::named_key_str(n)),
        }
        result
    }

    /// Map a string token to a [`Key`] value.
    ///
    /// Recognises all [`NamedKey`] variants (case-insensitive) plus common
    /// aliases (`"enter"` for Return, `"esc"` for Escape, `"pageup"` /
    /// `"pagedown"` without underscore). A single character is returned as
    /// [`Key::Char`]; multi-character unknown strings yield `None`.
    fn parse_key_name(s: &str) -> Option<Key> {
        let lower = s.to_lowercase();
        match lower.as_str() {
            "tab" => Some(Key::Named(NamedKey::Tab)),
            "iso_left_tab" => Some(Key::Named(NamedKey::IsoLeftTab)),
            "return" | "enter" => Some(Key::Named(NamedKey::Return)),
            "escape" | "esc" => Some(Key::Named(NamedKey::Escape)),
            "backspace" => Some(Key::Named(NamedKey::Backspace)),
            "delete" => Some(Key::Named(NamedKey::Delete)),
            "insert" => Some(Key::Named(NamedKey::Insert)),
            "home" => Some(Key::Named(NamedKey::Home)),
            "end" => Some(Key::Named(NamedKey::End)),
            "page_up" | "pageup" => Some(Key::Named(NamedKey::PageUp)),
            "page_down" | "pagedown" => Some(Key::Named(NamedKey::PageDown)),
            "up" => Some(Key::Named(NamedKey::Up)),
            "down" => Some(Key::Named(NamedKey::Down)),
            "left" => Some(Key::Named(NamedKey::Left)),
            "right" => Some(Key::Named(NamedKey::Right)),
            "space" => Some(Key::Char(' ')),
            "plus" => Some(Key::Char('+')),
            "minus" => Some(Key::Char('-')),
            "equal" => Some(Key::Char('=')),
            "period" => Some(Key::Char('.')),
            "f1" => Some(Key::Named(NamedKey::F1)),
            "f2" => Some(Key::Named(NamedKey::F2)),
            "f3" => Some(Key::Named(NamedKey::F3)),
            "f4" => Some(Key::Named(NamedKey::F4)),
            "f5" => Some(Key::Named(NamedKey::F5)),
            "f6" => Some(Key::Named(NamedKey::F6)),
            "f7" => Some(Key::Named(NamedKey::F7)),
            "f8" => Some(Key::Named(NamedKey::F8)),
            "f9" => Some(Key::Named(NamedKey::F9)),
            "f10" => Some(Key::Named(NamedKey::F10)),
            "f11" => Some(Key::Named(NamedKey::F11)),
            "f12" => Some(Key::Named(NamedKey::F12)),
            _ => {
                let mut chars = s.chars();
                let c = chars.next()?;
                if chars.next().is_some() {
                    return None;
                }
                Some(Key::Char(c))
            }
        }
    }

    /// Return the canonical config-string representation of a [`NamedKey`].
    fn named_key_str(key: NamedKey) -> &'static str {
        match key {
            NamedKey::Tab => "tab",
            NamedKey::IsoLeftTab => "iso_left_tab",
            NamedKey::Escape => "escape",
            NamedKey::Return => "return",
            NamedKey::Backspace => "backspace",
            NamedKey::Delete => "delete",
            NamedKey::Insert => "insert",
            NamedKey::Home => "home",
            NamedKey::End => "end",
            NamedKey::PageUp => "page_up",
            NamedKey::PageDown => "page_down",
            NamedKey::Up => "up",
            NamedKey::Down => "down",
            NamedKey::Left => "left",
            NamedKey::Right => "right",
            NamedKey::F1 => "f1",
            NamedKey::F2 => "f2",
            NamedKey::F3 => "f3",
            NamedKey::F4 => "f4",
            NamedKey::F5 => "f5",
            NamedKey::F6 => "f6",
            NamedKey::F7 => "f7",
            NamedKey::F8 => "f8",
            NamedKey::F9 => "f9",
            NamedKey::F10 => "f10",
            NamedKey::F11 => "f11",
            NamedKey::F12 => "f12",
        }
    }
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
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BoundAction {
    /// Dot-separated action name (e.g. `"terminal.copy"`).
    pub action: String,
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
    bindings: HashMap<KeyCombo, Binding>,
}

/// Where a binding came from, in display preference order: when an action has
/// several combos, [`KeybindTable::display_combo`] shows the lowest origin.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Origin {
    /// Bound by the user's `[keybindings]` config.
    User,
    /// Bound with [`KeybindTable::bind`]; the default table's primary combos.
    Primary,
    /// A default table's secondary combo for an action that has a primary one.
    Alternate,
}

/// A table entry: the dispatched action plus the origin that ranks it for display.
struct Binding {
    bound: BoundAction,
    origin: Origin,
}

impl KeybindTable {
    /// Creates an empty keybind table.
    pub fn new() -> Self {
        Self {
            bindings: HashMap::new(),
        }
    }

    /// Inserts or replaces a binding for the given key combination.
    pub fn bind(&mut self, combo: KeyCombo, action: impl Into<String>, mode: ConsumptionMode) {
        self.insert(combo, action.into(), mode, Origin::Primary);
    }

    /// Binds a secondary combo, never shown as the action's hint while a
    /// primary or user combo for it remains.
    fn bind_alternate(&mut self, combo: KeyCombo, action: &str, mode: ConsumptionMode) {
        self.insert(combo, action.to_string(), mode, Origin::Alternate);
    }

    /// Binds `combo`, replacing its previous action and origin.
    fn insert(&mut self, combo: KeyCombo, action: String, mode: ConsumptionMode, origin: Origin) {
        let bound = BoundAction { action, mode };
        self.bindings.insert(combo, Binding { bound, origin });
    }

    /// Removes the binding for `combo`, if any.
    pub fn unbind(&mut self, combo: &KeyCombo) {
        self.bindings.remove(combo);
    }

    /// Looks up the action bound to `combo`, returning `None` if unbound.
    pub fn lookup(&self, combo: &KeyCombo) -> Option<&BoundAction> {
        self.bindings.get(combo).map(|b| &b.bound)
    }

    /// Iterates over all `(combo, action)` pairs in the table.
    pub fn iter(&self) -> impl Iterator<Item = (&KeyCombo, &BoundAction)> {
        self.bindings.iter().map(|(combo, b)| (combo, &b.bound))
    }

    /// The one combo to show as `action`'s shortcut hint, `None` when nothing
    /// is bound to it.
    ///
    /// A combo from the user's config wins over the defaults, a default
    /// primary over its alternates (Ctrl+= over Ctrl+plus); a remaining tie
    /// goes to the smallest [`KeyCombo::to_config_str`], so the hint never
    /// depends on hash order.
    pub fn display_combo(&self, action: &str) -> Option<KeyCombo> {
        self.bindings
            .iter()
            .filter(|(_, b)| b.bound.action == action)
            .min_by_key(|(combo, b)| (b.origin, combo.to_config_str()))
            .map(|(combo, _)| *combo)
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
        // Font zoom (Tilix action names). Ctrl+equal is the unshifted key of
        // Ctrl+plus on US-like layouts.
        for (ch, action) in [
            ('=', "terminal.zoom-in"),
            ('-', "terminal.zoom-out"),
            ('0', "terminal.zoom-normal"),
        ] {
            table.bind(
                KeyCombo {
                    key: Key::Char(ch),
                    mods: KeyModifiers::CTRL,
                },
                action,
                consumed,
            );
        }
        table.bind_alternate(
            KeyCombo {
                key: Key::Char('+'),
                mods: KeyModifiers::CTRL,
            },
            "terminal.zoom-in",
            consumed,
        );
        // GTK's emoji-chooser key in text widgets. Ctrl+semicolon is left to
        // the terminal so that fewer Kitty-protocol keys are taken.
        table.bind(
            KeyCombo {
                key: Key::Char('.'),
                mods: KeyModifiers::CTRL,
            },
            "terminal.insert-emoji",
            consumed,
        );
        // Find (Ghostty and Tilix: Ctrl+Shift+F). Next/previous fall through to
        // the program unless this pane's card is open with a query
        // (`TerminalWidget::try_perform_action`).
        table.bind(
            KeyCombo {
                key: Key::Char('f'),
                mods: KeyModifiers::CTRL | KeyModifiers::SHIFT,
            },
            "terminal.find",
            consumed,
        );
        for (ch, action) in [('g', "terminal.find-next"), ('h', "terminal.find-previous")] {
            table.bind(
                KeyCombo {
                    key: Key::Char(ch),
                    mods: KeyModifiers::CTRL | KeyModifiers::SHIFT,
                },
                action,
                performable,
            );
        }
        // -- Pane (split / focus / resize) and tab maximize -------------------
        table.bind(
            KeyCombo {
                key: Key::Char('r'),
                mods: KeyModifiers::CTRL | KeyModifiers::ALT,
            },
            "pane.split-right",
            consumed,
        );
        table.bind(
            KeyCombo {
                key: Key::Char('d'),
                mods: KeyModifiers::CTRL | KeyModifiers::ALT,
            },
            "pane.split-down",
            consumed,
        );
        table.bind(
            KeyCombo {
                key: Key::Char('a'),
                mods: KeyModifiers::CTRL | KeyModifiers::ALT,
            },
            "pane.split-auto",
            consumed,
        );

        // Maximize (Tilix: "Maximize terminal", Ctrl+Shift+X).
        table.bind(
            KeyCombo {
                key: Key::Char('x'),
                mods: KeyModifiers::CTRL | KeyModifiers::SHIFT,
            },
            "tab.toggle-maximize",
            consumed,
        );

        // Focus navigation (Alt + arrow)
        table.bind(
            KeyCombo {
                key: Key::Named(NamedKey::Up),
                mods: KeyModifiers::ALT,
            },
            "pane.focus-up",
            consumed,
        );
        table.bind(
            KeyCombo {
                key: Key::Named(NamedKey::Down),
                mods: KeyModifiers::ALT,
            },
            "pane.focus-down",
            consumed,
        );
        table.bind(
            KeyCombo {
                key: Key::Named(NamedKey::Left),
                mods: KeyModifiers::ALT,
            },
            "pane.focus-left",
            consumed,
        );
        table.bind(
            KeyCombo {
                key: Key::Named(NamedKey::Right),
                mods: KeyModifiers::ALT,
            },
            "pane.focus-right",
            consumed,
        );

        // Resize (Shift+Alt + arrow)
        table.bind(
            KeyCombo {
                key: Key::Named(NamedKey::Up),
                mods: KeyModifiers::SHIFT | KeyModifiers::ALT,
            },
            "pane.resize-up",
            consumed,
        );
        table.bind(
            KeyCombo {
                key: Key::Named(NamedKey::Down),
                mods: KeyModifiers::SHIFT | KeyModifiers::ALT,
            },
            "pane.resize-down",
            consumed,
        );
        table.bind(
            KeyCombo {
                key: Key::Named(NamedKey::Left),
                mods: KeyModifiers::SHIFT | KeyModifiers::ALT,
            },
            "pane.resize-left",
            consumed,
        );
        table.bind(
            KeyCombo {
                key: Key::Named(NamedKey::Right),
                mods: KeyModifiers::SHIFT | KeyModifiers::ALT,
            },
            "pane.resize-right",
            consumed,
        );

        // -- Tab management -----------------------------------------------------
        table.bind(
            KeyCombo {
                key: Key::Char('t'),
                mods: KeyModifiers::CTRL | KeyModifiers::SHIFT,
            },
            "win.new-tab",
            consumed,
        );
        table.bind(
            KeyCombo {
                key: Key::Char('q'),
                mods: KeyModifiers::CTRL | KeyModifiers::SHIFT,
            },
            "win.close-tab",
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
        // F2 renames, as in file managers (Tilix leaves it unbound).
        table.bind(
            KeyCombo {
                key: Key::Named(NamedKey::F2),
                mods: KeyModifiers::NONE,
            },
            "tab.rename",
            consumed,
        );
        table.bind(
            KeyCombo {
                key: Key::Named(NamedKey::Tab),
                mods: KeyModifiers::CTRL,
            },
            "win.cycle-tabs",
            consumed,
        );
        table.bind(
            KeyCombo {
                key: Key::Named(NamedKey::IsoLeftTab),
                mods: KeyModifiers::CTRL | KeyModifiers::SHIFT,
            },
            "win.prev-tab",
            consumed,
        );
        table.bind_alternate(
            KeyCombo {
                key: Key::Named(NamedKey::PageUp),
                mods: KeyModifiers::CTRL,
            },
            "win.prev-tab",
            consumed,
        );
        table.bind_alternate(
            KeyCombo {
                key: Key::Named(NamedKey::PageDown),
                mods: KeyModifiers::CTRL,
            },
            "win.next-tab",
            consumed,
        );
        table.bind(
            KeyCombo {
                key: Key::Named(NamedKey::Home),
                mods: KeyModifiers::CTRL,
            },
            "win.first-tab",
            consumed,
        );
        table.bind(
            KeyCombo {
                key: Key::Named(NamedKey::End),
                mods: KeyModifiers::CTRL,
            },
            "win.last-tab",
            consumed,
        );

        // Alt+1..9 → win.switch-tab-N
        for digit in 1u8..=9 {
            let ch = char::from(b'0' + digit);
            let action = match digit {
                1 => "win.switch-tab-1",
                2 => "win.switch-tab-2",
                3 => "win.switch-tab-3",
                4 => "win.switch-tab-4",
                5 => "win.switch-tab-5",
                6 => "win.switch-tab-6",
                7 => "win.switch-tab-7",
                8 => "win.switch-tab-8",
                9 => "win.switch-tab-9",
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

    /// Applies user config keybinding overrides on top of the current table.
    ///
    /// Each entry maps a canonical combo string (as produced by
    /// [`KeyCombo::to_config_str`]) to an action name. An empty action
    /// string unbinds the key. Invalid combo strings are silently skipped
    /// (validation should happen at parse time in `Config::from_toml`).
    pub fn apply_config_overrides(&mut self, overrides: &HashMap<String, String>) {
        for (combo_str, action) in overrides {
            let Some(combo) = KeyCombo::from_config_str(combo_str) else {
                continue;
            };
            if action.is_empty() {
                self.unbind(&combo);
            } else {
                let mode = canonical_mode(action);
                self.insert(combo, action.clone(), mode, Origin::User);
            }
        }
    }

    /// Rebuilds the table from defaults plus config overrides.
    ///
    /// This is the hot-reload entry point: replace everything with defaults,
    /// then layer user overrides on top.
    pub fn rebuild_with_overrides(&mut self, overrides: &HashMap<String, String>) {
        let defaults = Self::defaults();
        self.bindings = defaults.bindings;
        self.apply_config_overrides(overrides);
    }
}

impl Default for KeybindTable {
    fn default() -> Self {
        Self::new()
    }
}

/// Returns the canonical [`ConsumptionMode`] for a known action name.
///
/// `terminal.copy` (no selection), `terminal.find-next` and
/// `terminal.find-previous` (no open card with a query) are `Performable`:
/// they fall through to the program when they cannot run. Every other action
/// -- including unknown names from user config -- is `Consumed`.
pub fn canonical_mode(action: &str) -> ConsumptionMode {
    match action {
        "terminal.copy" | "terminal.find-next" | "terminal.find-previous" => {
            ConsumptionMode::Performable
        }
        _ => ConsumptionMode::Consumed,
    }
}

// ---------------------------------------------------------------------------
// ActionSection / ActionMeta — display metadata for shortcuts UI
// ---------------------------------------------------------------------------

/// Grouping category for a keybind action in a shortcuts window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActionSection {
    /// Per-pane terminal actions (copy, paste, close, font zoom, emoji).
    Terminal,
    /// The pane's find card: open it, next and previous match.
    Search,
    /// Pane layout actions (split, focus, resize).
    Pane,
    /// Tab management (create, close, switch, overview, maximize, rename).
    Tab,
}

impl ActionSection {
    /// The section's heading in the shortcuts window; `.tr()` at the display.
    pub fn label(self) -> Msg {
        match self {
            // Translators: [group-title] Keyboard Shortcuts › Terminal section. Shortcuts that act on the focused pane's terminal. Max 40 chars.
            Self::Terminal => pgettext_noop("shortcut", "Terminal"),
            // Translators: [group-title] Keyboard Shortcuts › Search section. Shortcuts that find text in the focused pane's terminal. Max 40 chars.
            Self::Search => pgettext_noop("shortcut", "Search"),
            // Translators: [group-title] Keyboard Shortcuts › Pane section. Shortcuts that split, focus and resize panes. Max 40 chars.
            Self::Pane => pgettext_noop("shortcut", "Pane"),
            // Translators: [group-title] Keyboard Shortcuts › Tab section. Shortcuts that create, close and switch tabs. Max 40 chars.
            Self::Tab => pgettext_noop("shortcut", "Tab"),
        }
    }
}

/// Human-readable metadata for a bindable action.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActionMeta {
    /// Short label next to the key combo, a `shortcut` msgid: `.tr()` in the
    /// shortcuts window, `.english()` in `tililix list keys`.
    pub label: Msg,
    /// Which section this action belongs to in a grouped shortcuts view.
    pub section: ActionSection,
    /// Sort position within the section (lower = earlier).
    pub display_order: u16,
}

/// Returns the full action-name → metadata map for all default-bound actions.
///
/// This registry is the single source of display labels and section groupings
/// consumed by the shortcuts window. It is deliberately separate from
/// [`KeybindTable`] so that metadata and binding logic evolve independently.
pub fn action_registry() -> HashMap<&'static str, ActionMeta> {
    let mut m = HashMap::new();

    let t = ActionSection::Terminal;
    let p = ActionSection::Pane;
    let tab = ActionSection::Tab;

    // Terminal
    m.insert(
        "terminal.copy",
        ActionMeta {
            // Translators: [row-title] Keyboard Shortcuts › Terminal. Copies the selected text to the clipboard. Max 40 chars.
            label: pgettext_noop("shortcut", "Copy"),
            section: t,
            display_order: 0,
        },
    );
    m.insert(
        "terminal.paste",
        ActionMeta {
            // Translators: [row-title] Keyboard Shortcuts › Terminal. Pastes the clipboard into the focused terminal. Max 40 chars.
            label: pgettext_noop("shortcut", "Paste"),
            section: t,
            display_order: 1,
        },
    );
    m.insert(
        "terminal.close",
        ActionMeta {
            // Translators: [row-title] Keyboard Shortcuts › Terminal. Closes the focused pane and ends its program. Max 40 chars.
            label: pgettext_noop("shortcut", "Close Pane"),
            section: t,
            display_order: 2,
        },
    );
    for (action, label, display_order) in [
        // Translators: [row-title] Keyboard Shortcuts › Terminal. Makes the focused pane's text larger. Max 40 chars.
        ("terminal.zoom-in", pgettext_noop("shortcut", "Zoom In"), 3),
        (
            "terminal.zoom-out",
            // Translators: [row-title] Keyboard Shortcuts › Terminal. Makes the focused pane's text smaller. Max 40 chars.
            pgettext_noop("shortcut", "Zoom Out"),
            4,
        ),
        (
            "terminal.zoom-normal",
            // Translators: [row-title] Keyboard Shortcuts › Terminal. Returns the focused pane's text to the profile's font size. Max 40 chars.
            pgettext_noop("shortcut", "Reset Zoom"),
            5,
        ),
        (
            "terminal.insert-emoji",
            // Translators: [row-title] Keyboard Shortcuts › Terminal. Opens the emoji chooser to type an emoji into the terminal. Max 40 chars.
            pgettext_noop("shortcut", "Insert Emoji"),
            6,
        ),
    ] {
        m.insert(
            action,
            ActionMeta {
                label,
                section: t,
                display_order,
            },
        );
    }

    let search = ActionSection::Search;
    for (action, label, display_order) in [
        // Translators: [row-title] Keyboard Shortcuts › Search. Opens the find bar of the focused pane. Max 40 chars.
        ("terminal.find", pgettext_noop("shortcut", "Find"), 0),
        (
            "terminal.find-next",
            // Translators: [row-title] Keyboard Shortcuts › Search. Selects the next match of the search. Max 40 chars.
            pgettext_noop("shortcut", "Find Next"),
            1,
        ),
        (
            "terminal.find-previous",
            // Translators: [row-title] Keyboard Shortcuts › Search. Selects the previous match of the search. Max 40 chars.
            pgettext_noop("shortcut", "Find Previous"),
            2,
        ),
    ] {
        m.insert(
            action,
            ActionMeta {
                label,
                section: search,
                display_order,
            },
        );
    }

    // Pane — splits
    m.insert(
        "pane.split-right",
        ActionMeta {
            // Translators: [row-title, physical] Keyboard Shortcuts › Pane. Splits the pane and puts the new one on its right, also in right-to-left languages. Max 40 chars.
            label: pgettext_noop("shortcut", "Split Right"),
            section: p,
            display_order: 0,
        },
    );
    m.insert(
        "pane.split-down",
        ActionMeta {
            // Translators: [row-title, physical] Keyboard Shortcuts › Pane. Splits the pane and puts the new one below it. Max 40 chars.
            label: pgettext_noop("shortcut", "Split Down"),
            section: p,
            display_order: 1,
        },
    );
    m.insert(
        "pane.split-auto",
        ActionMeta {
            // Translators: [row-title] Keyboard Shortcuts › Pane. Splits the pane along its longer side. Max 40 chars.
            label: pgettext_noop("shortcut", "Split Auto"),
            section: p,
            display_order: 2,
        },
    );

    // Pane — focus navigation
    m.insert(
        "pane.focus-up",
        ActionMeta {
            // Translators: [row-title, physical] Keyboard Shortcuts › Pane. Moves the focus to the pane above. Max 40 chars.
            label: pgettext_noop("shortcut", "Focus Up"),
            section: p,
            display_order: 10,
        },
    );
    m.insert(
        "pane.focus-down",
        ActionMeta {
            // Translators: [row-title, physical] Keyboard Shortcuts › Pane. Moves the focus to the pane below. Max 40 chars.
            label: pgettext_noop("shortcut", "Focus Down"),
            section: p,
            display_order: 11,
        },
    );
    m.insert(
        "pane.focus-left",
        ActionMeta {
            // Translators: [row-title, physical] Keyboard Shortcuts › Pane. Moves the focus to the pane on the left, also in right-to-left languages. Max 40 chars.
            label: pgettext_noop("shortcut", "Focus Left"),
            section: p,
            display_order: 12,
        },
    );
    m.insert(
        "pane.focus-right",
        ActionMeta {
            // Translators: [row-title, physical] Keyboard Shortcuts › Pane. Moves the focus to the pane on the right, also in right-to-left languages. Max 40 chars.
            label: pgettext_noop("shortcut", "Focus Right"),
            section: p,
            display_order: 13,
        },
    );

    // Pane — resize
    m.insert(
        "pane.resize-up",
        ActionMeta {
            // Translators: [row-title, physical] Keyboard Shortcuts › Pane. Moves the pane's divider upwards. Max 40 chars.
            label: pgettext_noop("shortcut", "Resize Up"),
            section: p,
            display_order: 20,
        },
    );
    m.insert(
        "pane.resize-down",
        ActionMeta {
            // Translators: [row-title, physical] Keyboard Shortcuts › Pane. Moves the pane's divider downwards. Max 40 chars.
            label: pgettext_noop("shortcut", "Resize Down"),
            section: p,
            display_order: 21,
        },
    );
    m.insert(
        "pane.resize-left",
        ActionMeta {
            // Translators: [row-title, physical] Keyboard Shortcuts › Pane. Moves the pane's divider to the left, also in right-to-left languages. Max 40 chars.
            label: pgettext_noop("shortcut", "Resize Left"),
            section: p,
            display_order: 22,
        },
    );
    m.insert(
        "pane.resize-right",
        ActionMeta {
            // Translators: [row-title, physical] Keyboard Shortcuts › Pane. Moves the pane's divider to the right, also in right-to-left languages. Max 40 chars.
            label: pgettext_noop("shortcut", "Resize Right"),
            section: p,
            display_order: 23,
        },
    );

    // Tab — management
    m.insert(
        "win.new-tab",
        ActionMeta {
            // Translators: [row-title] Keyboard Shortcuts › Tab. Opens a new tab. Max 40 chars.
            label: pgettext_noop("shortcut", "New Tab"),
            section: tab,
            display_order: 0,
        },
    );
    m.insert(
        "win.close-tab",
        ActionMeta {
            // Translators: [row-title] Keyboard Shortcuts › Tab. Closes the current tab and every pane in it. Max 40 chars.
            label: pgettext_noop("shortcut", "Close Tab"),
            section: tab,
            display_order: 1,
        },
    );
    m.insert(
        "win.next-tab",
        ActionMeta {
            // Translators: [row-title] Keyboard Shortcuts › Tab. Selects the tab after the current one. Max 40 chars.
            label: pgettext_noop("shortcut", "Next Tab"),
            section: tab,
            display_order: 2,
        },
    );
    m.insert(
        "win.prev-tab",
        ActionMeta {
            // Translators: [row-title] Keyboard Shortcuts › Tab. Selects the tab before the current one. Max 40 chars.
            label: pgettext_noop("shortcut", "Previous Tab"),
            section: tab,
            display_order: 3,
        },
    );
    m.insert(
        "win.cycle-tabs",
        ActionMeta {
            // Translators: [row-title] Keyboard Shortcuts › Tab. Selects the tab used before the current one; holding Ctrl opens a list of tabs to pick from. Max 40 chars.
            label: pgettext_noop("shortcut", "Switch to Recently Used Tab"),
            section: tab,
            display_order: 9,
        },
    );
    m.insert(
        "win.first-tab",
        ActionMeta {
            // Translators: [row-title] Keyboard Shortcuts › Tab. Selects the first tab. Max 40 chars.
            label: pgettext_noop("shortcut", "First Tab"),
            section: tab,
            display_order: 4,
        },
    );
    m.insert(
        "win.last-tab",
        ActionMeta {
            // Translators: [row-title] Keyboard Shortcuts › Tab. Selects the last tab. Max 40 chars.
            label: pgettext_noop("shortcut", "Last Tab"),
            section: tab,
            display_order: 5,
        },
    );
    m.insert(
        "win.toggle-overview",
        ActionMeta {
            // Translators: [row-title] Keyboard Shortcuts › Tab. Shows the tab overview, or hides it when it is open. Max 40 chars.
            label: pgettext_noop("shortcut", "Toggle Overview"),
            section: tab,
            display_order: 6,
        },
    );
    m.insert(
        "tab.toggle-maximize",
        ActionMeta {
            // Translators: [row-title] Keyboard Shortcuts › Tab. Fills the tab with the focused pane, or restores the layout when it is maximized. Max 40 chars.
            label: pgettext_noop("shortcut", "Toggle Maximize"),
            section: tab,
            display_order: 7,
        },
    );
    m.insert(
        "tab.rename",
        ActionMeta {
            // Translators: [row-title] Keyboard Shortcuts › Tab. Opens the field to type a new title for the current tab. Max 40 chars.
            label: pgettext_noop("shortcut", "Rename Tab"),
            section: tab,
            display_order: 8,
        },
    );

    // Tab — direct switching
    m.insert(
        "win.switch-tab-1",
        ActionMeta {
            // Translators: [row-title] Keyboard Shortcuts › Tab. Selects the first tab. Keep the digit 1. Max 40 chars.
            label: pgettext_noop("shortcut", "Switch to Tab 1"),
            section: tab,
            display_order: 10,
        },
    );
    m.insert(
        "win.switch-tab-2",
        ActionMeta {
            // Translators: [row-title] Keyboard Shortcuts › Tab. Selects the second tab. Keep the digit 2. Max 40 chars.
            label: pgettext_noop("shortcut", "Switch to Tab 2"),
            section: tab,
            display_order: 11,
        },
    );
    m.insert(
        "win.switch-tab-3",
        ActionMeta {
            // Translators: [row-title] Keyboard Shortcuts › Tab. Selects the third tab. Keep the digit 3. Max 40 chars.
            label: pgettext_noop("shortcut", "Switch to Tab 3"),
            section: tab,
            display_order: 12,
        },
    );
    m.insert(
        "win.switch-tab-4",
        ActionMeta {
            // Translators: [row-title] Keyboard Shortcuts › Tab. Selects the fourth tab. Keep the digit 4. Max 40 chars.
            label: pgettext_noop("shortcut", "Switch to Tab 4"),
            section: tab,
            display_order: 13,
        },
    );
    m.insert(
        "win.switch-tab-5",
        ActionMeta {
            // Translators: [row-title] Keyboard Shortcuts › Tab. Selects the fifth tab. Keep the digit 5. Max 40 chars.
            label: pgettext_noop("shortcut", "Switch to Tab 5"),
            section: tab,
            display_order: 14,
        },
    );
    m.insert(
        "win.switch-tab-6",
        ActionMeta {
            // Translators: [row-title] Keyboard Shortcuts › Tab. Selects the sixth tab. Keep the digit 6. Max 40 chars.
            label: pgettext_noop("shortcut", "Switch to Tab 6"),
            section: tab,
            display_order: 15,
        },
    );
    m.insert(
        "win.switch-tab-7",
        ActionMeta {
            // Translators: [row-title] Keyboard Shortcuts › Tab. Selects the seventh tab. Keep the digit 7. Max 40 chars.
            label: pgettext_noop("shortcut", "Switch to Tab 7"),
            section: tab,
            display_order: 16,
        },
    );
    m.insert(
        "win.switch-tab-8",
        ActionMeta {
            // Translators: [row-title] Keyboard Shortcuts › Tab. Selects the eighth tab. Keep the digit 8. Max 40 chars.
            label: pgettext_noop("shortcut", "Switch to Tab 8"),
            section: tab,
            display_order: 17,
        },
    );
    m.insert(
        "win.switch-tab-9",
        ActionMeta {
            // Translators: [row-title] Keyboard Shortcuts › Tab. Selects the ninth tab. Keep the digit 9. Max 40 chars.
            label: pgettext_noop("shortcut", "Switch to Tab 9"),
            section: tab,
            display_order: 18,
        },
    );

    m
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn action_labels_are_shortcut_msgids() {
        let meta = &action_registry()["tab.rename"];
        assert_eq!(meta.label.english(), "Rename Tab");
        assert_eq!(meta.label.ctxt, "shortcut");
        assert_eq!(
            ActionSection::Pane.label(),
            pgettext_noop("shortcut", "Pane")
        );
    }

    #[test]
    fn defaults_contains_expected_count() {
        let table = KeybindTable::defaults();
        // 3 terminal + 4 zoom + 1 emoji + 3 split + 1 maximize + 4 focus
        // + 4 resize + 3 win-mgmt + 6 tab-nav + 9 alt-digit = 38
        // (Ctrl+Tab is win.cycle-tabs and Ctrl+PageDown is win.next-tab:
        // separate combos, so alternates only push the count up.)
        assert!(
            table.bindings.len() >= 38,
            "expected at least 38 default bindings, got {}",
            table.bindings.len()
        );
    }

    #[test]
    fn ctrl_tab_cycles_by_recent_use_and_page_down_keeps_bar_order() {
        let table = KeybindTable::defaults();
        let action = |s: &str| table.lookup(&combo(s)).map(|b| b.action.as_str());
        assert_eq!(action("ctrl+tab"), Some("win.cycle-tabs"));
        assert_eq!(action("ctrl+page_down"), Some("win.next-tab"));
        assert_eq!(action("ctrl+page_up"), Some("win.prev-tab"));
        assert_eq!(action("ctrl+shift+iso_left_tab"), Some("win.prev-tab"));
    }

    #[test]
    fn an_override_can_bind_ctrl_tab_back_to_next_tab() {
        let mut table = KeybindTable::defaults();
        table.rebuild_with_overrides(&overrides(&[("ctrl+tab", "win.next-tab")]));
        assert_eq!(
            table.lookup(&combo("ctrl+tab")).map(|b| b.action.as_str()),
            Some("win.next-tab")
        );
    }

    #[test]
    fn the_recent_tab_action_is_registered_in_the_tab_section() {
        let meta = &action_registry()["win.cycle-tabs"];
        assert_eq!(meta.label.english(), "Switch to Recently Used Tab");
        assert_eq!(meta.label.ctxt, "shortcut");
        assert_eq!(meta.section, ActionSection::Tab);
    }

    #[test]
    fn renamed_actions_map_straight_to_current_actions() {
        let registry = action_registry();
        for &(old, new) in RENAMED_ACTIONS {
            assert!(registry.contains_key(new), "{old} -> {new}: not an action");
            assert!(!registry.contains_key(old), "{old} is still an action");
        }
    }

    #[test]
    fn lookup_returns_bound_action() {
        let table = KeybindTable::defaults();
        let combo = KeyCombo {
            key: Key::Char('r'),
            mods: KeyModifiers::CTRL | KeyModifiers::ALT,
        };
        let bound = table.lookup(&combo).expect("Ctrl+Alt+R should be bound");
        assert_eq!(bound.action, "pane.split-right");
        assert_eq!(bound.mode, ConsumptionMode::Consumed);
    }

    #[test]
    fn toggle_maximize_is_bound_to_ctrl_shift_x() {
        let table = KeybindTable::defaults();
        let combo = KeyCombo {
            key: Key::Char('x'),
            mods: KeyModifiers::CTRL | KeyModifiers::SHIFT,
        };
        let bound = table.lookup(&combo).expect("Ctrl+Shift+X should be bound");
        assert_eq!(bound.action, "tab.toggle-maximize");
        assert_eq!(bound.mode, ConsumptionMode::Consumed);
    }

    #[test]
    fn rename_is_bound_to_f2_and_can_be_unbound() {
        let f2 = KeyCombo::from_config_str("f2").expect("f2 parses");
        let bound = KeybindTable::defaults()
            .lookup(&f2)
            .expect("F2 should be bound")
            .clone();
        assert_eq!(bound.action, "tab.rename");
        assert_eq!(bound.mode, ConsumptionMode::Consumed);

        let mut table = KeybindTable::defaults();
        table.apply_config_overrides(&HashMap::from([("f2".to_string(), String::new())]));
        assert!(table.lookup(&f2).is_none(), "\"f2\" = \"\" unbinds it");
    }

    #[test]
    fn lookup_returns_none_for_unbound() {
        let table = KeybindTable::defaults();
        let combo = KeyCombo {
            key: Key::Char('k'),
            mods: KeyModifiers::CTRL | KeyModifiers::SHIFT,
        };
        assert!(
            table.lookup(&combo).is_none(),
            "Ctrl+Shift+K should not be bound by default"
        );
    }

    #[test]
    fn find_shortcuts_are_bound_with_their_modes() {
        let table = KeybindTable::defaults();
        for (spelled, action, mode) in [
            ("ctrl+shift+f", "terminal.find", ConsumptionMode::Consumed),
            (
                "ctrl+shift+g",
                "terminal.find-next",
                ConsumptionMode::Performable,
            ),
            (
                "ctrl+shift+h",
                "terminal.find-previous",
                ConsumptionMode::Performable,
            ),
        ] {
            let bound = table.lookup(&combo(spelled)).expect(spelled);
            assert_eq!(bound.action, action, "{spelled}");
            assert_eq!(bound.mode, mode, "{spelled}");
        }
    }

    #[test]
    fn find_next_and_previous_are_performable_when_rebound() {
        assert_eq!(
            canonical_mode("terminal.find-next"),
            ConsumptionMode::Performable
        );
        assert_eq!(
            canonical_mode("terminal.find-previous"),
            ConsumptionMode::Performable
        );
        assert_eq!(canonical_mode("terminal.find"), ConsumptionMode::Consumed);
        let mut table = KeybindTable::defaults();
        table.rebuild_with_overrides(&overrides(&[("ctrl+alt+n", "terminal.find-next")]));
        assert_eq!(
            table.lookup(&combo("ctrl+alt+n")).expect("bound").mode,
            ConsumptionMode::Performable
        );
    }

    #[test]
    fn the_search_section_holds_exactly_the_three_find_actions() {
        let registry = action_registry();
        let mut search: Vec<(&str, &str, u16)> = registry
            .iter()
            .filter(|(_, m)| m.section == ActionSection::Search)
            .map(|(a, m)| (*a, m.label.english(), m.display_order))
            .collect();
        search.sort_by_key(|(_, _, order)| *order);
        assert_eq!(
            search,
            [
                ("terminal.find", "Find", 0),
                ("terminal.find-next", "Find Next", 1),
                ("terminal.find-previous", "Find Previous", 2),
            ]
        );
        assert_eq!(ActionSection::Search.label().english(), "Search");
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
                1 => "win.switch-tab-1",
                2 => "win.switch-tab-2",
                3 => "win.switch-tab-3",
                4 => "win.switch-tab-4",
                5 => "win.switch-tab-5",
                6 => "win.switch-tab-6",
                7 => "win.switch-tab-7",
                8 => "win.switch-tab-8",
                9 => "win.switch-tab-9",
                _ => unreachable!(),
            };
            let bound = table
                .lookup(&combo)
                .unwrap_or_else(|| panic!("Alt+{digit} should be bound"));
            assert_eq!(bound.action, expected_action, "Alt+{digit} action mismatch");
            assert_eq!(bound.mode, ConsumptionMode::Consumed);
        }
    }

    #[test]
    fn canonical_mode_copy_is_performable() {
        assert_eq!(
            canonical_mode("terminal.copy"),
            ConsumptionMode::Performable
        );
    }

    #[test]
    fn canonical_mode_unknown_is_consumed() {
        assert_eq!(canonical_mode("terminal.paste"), ConsumptionMode::Consumed);
        assert_eq!(canonical_mode("custom.action"), ConsumptionMode::Consumed);
        assert_eq!(canonical_mode(""), ConsumptionMode::Consumed);
    }

    #[test]
    fn apply_config_overrides_adds_new_binding() {
        let mut table = KeybindTable::defaults();
        let mut overrides = HashMap::new();
        overrides.insert("ctrl+shift+g".to_string(), "custom.action".to_string());
        table.apply_config_overrides(&overrides);
        let combo = KeyCombo::from_config_str("ctrl+shift+g").expect("combo should parse");
        let bound = table.lookup(&combo).expect("override should be bound");
        assert_eq!(bound.action, "custom.action");
        assert_eq!(bound.mode, ConsumptionMode::Consumed);
    }

    #[test]
    fn apply_config_overrides_replaces_existing() {
        let mut table = KeybindTable::defaults();
        let mut overrides = HashMap::new();
        overrides.insert("ctrl+shift+c".to_string(), "custom.copy".to_string());
        table.apply_config_overrides(&overrides);
        let combo = KeyCombo::from_config_str("ctrl+shift+c").expect("combo should parse");
        let bound = table.lookup(&combo).expect("override should be bound");
        assert_eq!(bound.action, "custom.copy");
    }

    #[test]
    fn apply_config_overrides_unbinds_empty() {
        let mut table = KeybindTable::defaults();
        let mut overrides = HashMap::new();
        overrides.insert("ctrl+shift+c".to_string(), String::new());
        table.apply_config_overrides(&overrides);
        let combo = KeyCombo::from_config_str("ctrl+shift+c").expect("combo should parse");
        assert!(table.lookup(&combo).is_none());
    }

    #[test]
    fn apply_config_overrides_copy_is_performable() {
        let mut table = KeybindTable::new();
        let mut overrides = HashMap::new();
        overrides.insert("ctrl+shift+x".to_string(), "terminal.copy".to_string());
        table.apply_config_overrides(&overrides);
        let combo = KeyCombo::from_config_str("ctrl+shift+x").expect("combo should parse");
        let bound = table.lookup(&combo).expect("should be bound");
        assert_eq!(bound.mode, ConsumptionMode::Performable);
    }

    #[test]
    fn rebuild_with_overrides_restores_defaults() {
        let mut table = KeybindTable::defaults();
        let combo = KeyCombo::from_config_str("ctrl+shift+c").expect("combo should parse");
        table.unbind(&combo);
        assert!(table.lookup(&combo).is_none());

        table.rebuild_with_overrides(&HashMap::new());
        assert!(table.lookup(&combo).is_some());
    }

    #[test]
    fn rebuild_with_overrides_applies_and_replaces() {
        let mut table = KeybindTable::defaults();
        let combo = KeyCombo::from_config_str("ctrl+shift+c").expect("combo should parse");

        let mut overrides = HashMap::new();
        overrides.insert("ctrl+shift+c".to_string(), "custom.action".to_string());
        table.rebuild_with_overrides(&overrides);
        let bound = table.lookup(&combo).expect("override should be bound");
        assert_eq!(bound.action, "custom.action");

        let mut new_overrides = HashMap::new();
        new_overrides.insert("ctrl+shift+c".to_string(), "another.action".to_string());
        table.rebuild_with_overrides(&new_overrides);
        let bound = table.lookup(&combo).expect("new override should be bound");
        assert_eq!(bound.action, "another.action");
    }

    #[test]
    fn zoom_and_emoji_shortcuts_are_bound_by_default() {
        let table = KeybindTable::defaults();
        for (combo, action) in [
            ("ctrl+period", "terminal.insert-emoji"),
            ("ctrl+.", "terminal.insert-emoji"),
            ("ctrl+plus", "terminal.zoom-in"),
            ("ctrl+equal", "terminal.zoom-in"),
            ("ctrl+=", "terminal.zoom-in"),
            ("ctrl+minus", "terminal.zoom-out"),
            ("ctrl+-", "terminal.zoom-out"),
            ("ctrl+0", "terminal.zoom-normal"),
        ] {
            let parsed = KeyCombo::from_config_str(combo).expect(combo);
            let bound = table.lookup(&parsed).expect(combo);
            assert_eq!(bound.action, action, "{combo}");
            assert_eq!(bound.mode, ConsumptionMode::Consumed, "{combo}");
        }
        let shifted = KeyCombo::from_config_str("ctrl+shift+plus").expect("parses");
        assert!(table.lookup(&shifted).is_none(), "no shifted duplicate");
    }

    fn combo(s: &str) -> KeyCombo {
        KeyCombo::from_config_str(s).expect(s)
    }

    fn overrides(pairs: &[(&str, &str)]) -> HashMap<String, String> {
        pairs
            .iter()
            .map(|&(c, a)| (c.to_string(), a.to_string()))
            .collect()
    }

    #[test]
    fn display_combo_prefers_the_default_primary_over_alternates() {
        let table = KeybindTable::defaults();
        for (action, shown) in [
            ("terminal.zoom-in", "ctrl+equal"),
            ("win.cycle-tabs", "ctrl+tab"),
            ("win.next-tab", "ctrl+page_down"),
            ("win.prev-tab", "ctrl+shift+iso_left_tab"),
            ("pane.split-right", "ctrl+alt+r"),
        ] {
            assert_eq!(table.display_combo(action), Some(combo(shown)), "{action}");
        }
    }

    #[test]
    fn display_combo_shows_a_user_combo_over_the_defaults() {
        let mut table = KeybindTable::defaults();
        table.rebuild_with_overrides(&overrides(&[("ctrl+shift+r", "pane.split-right")]));
        assert_eq!(
            table.display_combo("pane.split-right"),
            Some(combo("ctrl+shift+r"))
        );
        // The default combo still dispatches; only the hint moves.
        assert!(table.lookup(&combo("ctrl+alt+r")).is_some());
    }

    #[test]
    fn display_combo_falls_back_then_hides_as_the_user_unbinds() {
        let mut table = KeybindTable::defaults();
        table.rebuild_with_overrides(&overrides(&[("ctrl+tab", "")]));
        assert_eq!(table.display_combo("win.cycle-tabs"), None);
        assert_eq!(
            table.display_combo("win.next-tab"),
            Some(combo("ctrl+page_down"))
        );

        table.rebuild_with_overrides(&overrides(&[("ctrl+alt+r", "")]));
        assert_eq!(table.display_combo("pane.split-right"), None);
        // Rebinding a combo to another action moves it away too.
        table.rebuild_with_overrides(&overrides(&[("ctrl+shift+t", "pane.split-down")]));
        assert_eq!(table.display_combo("win.new-tab"), None);
        assert_eq!(table.display_combo("no.such-action"), None);
    }

    #[test]
    fn display_combo_breaks_ties_by_config_string() {
        let user = overrides(&[
            ("ctrl+shift+y", "pane.split-down"),
            ("ctrl+shift+b", "pane.split-down"),
            ("ctrl+shift+k", "pane.split-down"),
        ]);
        for _ in 0..20 {
            let mut table = KeybindTable::defaults();
            table.rebuild_with_overrides(&user);
            assert_eq!(
                table.display_combo("pane.split-down"),
                Some(combo("ctrl+shift+b"))
            );
        }
        let mut plain = KeybindTable::new();
        plain.bind(combo("ctrl+z"), "x.y", ConsumptionMode::Consumed);
        plain.bind(combo("ctrl+a"), "x.y", ConsumptionMode::Consumed);
        assert_eq!(plain.display_combo("x.y"), Some(combo("ctrl+a")));
    }

    #[test]
    fn display_combo_shows_a_combo_bound_under_a_renamed_action() {
        let (cfg, _) = crate::config::Config::from_toml(
            "[keybindings]\n\"ctrl+shift+e\" = \"session.add-right\"\n",
        );
        let mut table = KeybindTable::defaults();
        table.rebuild_with_overrides(&cfg.keybindings);
        assert_eq!(
            table.display_combo("pane.split-right"),
            Some(combo("ctrl+shift+e"))
        );
    }

    #[test]
    fn display_parts_order_modifiers_ctrl_alt_shift_super_then_the_key() {
        use DisplayPart::{Key as K, Modifier as M};
        let (ctrl, alt, shift, sup) = (
            KeyModifiers::CTRL,
            KeyModifiers::ALT,
            KeyModifiers::SHIFT,
            KeyModifiers::SUPER,
        );
        for (spelled, parts) in [
            ("ctrl+shift+c", vec![M(ctrl), M(shift), K(Key::Char('c'))]),
            ("shift+ctrl+t", vec![M(ctrl), M(shift), K(Key::Char('t'))]),
            ("ctrl+alt+r", vec![M(ctrl), M(alt), K(Key::Char('r'))]),
            (
                "super+shift+alt+ctrl+x",
                vec![M(ctrl), M(alt), M(shift), M(sup), K(Key::Char('x'))],
            ),
            (
                "ctrl+page_down",
                vec![M(ctrl), K(Key::Named(NamedKey::PageDown))],
            ),
            ("f2", vec![K(Key::Named(NamedKey::F2))]),
        ] {
            assert_eq!(combo(spelled).display_parts(), parts, "{spelled}");
        }
    }

    #[test]
    fn display_parts_of_the_sentinel_are_empty() {
        let sentinel = KeyCombo {
            key: Key::Char('\0'),
            mods: KeyModifiers::CTRL,
        };
        assert!(sentinel.display_parts().is_empty());
    }

    #[test]
    fn action_registry_covers_defaults() {
        let table = KeybindTable::defaults();
        let registry = action_registry();
        for (_combo, bound) in table.iter() {
            assert!(
                registry.contains_key(bound.action.as_str()),
                "action {:?} is bound in defaults but missing from action_registry",
                bound.action
            );
        }
    }
}

#[cfg(test)]
mod config_str_tests {
    use super::*;

    #[test]
    fn parse_simple_char() {
        let combo = KeyCombo::from_config_str("c").expect("single char should parse");
        assert_eq!(combo.key, Key::Char('c'));
        assert_eq!(combo.mods, KeyModifiers::NONE);
    }

    #[test]
    fn parse_ctrl_shift_char() {
        let combo = KeyCombo::from_config_str("ctrl+shift+c").expect("ctrl+shift+c should parse");
        assert_eq!(combo.key, Key::Char('c'));
        assert!(combo.mods.contains(KeyModifiers::CTRL));
        assert!(combo.mods.contains(KeyModifiers::SHIFT));
    }

    #[test]
    fn parse_modifier_order_independent() {
        let a = KeyCombo::from_config_str("ctrl+shift+c").expect("ctrl+shift+c should parse");
        let b = KeyCombo::from_config_str("shift+ctrl+c").expect("shift+ctrl+c should parse");
        assert_eq!(a, b);
    }

    #[test]
    fn parse_case_insensitive_modifiers() {
        let a = KeyCombo::from_config_str("Ctrl+Shift+c").expect("mixed-case should parse");
        let b = KeyCombo::from_config_str("ctrl+shift+c").expect("lowercase should parse");
        assert_eq!(a, b);
    }

    #[test]
    fn parse_named_key() {
        let combo = KeyCombo::from_config_str("ctrl+shift+f1").expect("ctrl+shift+f1 should parse");
        assert_eq!(combo.key, Key::Named(NamedKey::F1));
    }

    #[test]
    fn parse_space() {
        let combo = KeyCombo::from_config_str("ctrl+space").expect("ctrl+space should parse");
        assert_eq!(combo.key, Key::Char(' '));
    }

    #[test]
    fn parse_invalid_key() {
        assert!(KeyCombo::from_config_str("ctrl+shift+zzz").is_none());
    }

    #[test]
    fn parse_empty() {
        assert!(KeyCombo::from_config_str("").is_none());
    }

    #[test]
    fn round_trip() {
        let combos = vec![
            "ctrl+shift+c",
            "alt+f4",
            "super+return",
            "ctrl+shift+page_up",
            "f12",
            "ctrl+space",
        ];
        for s in combos {
            let parsed = KeyCombo::from_config_str(s).expect("should parse");
            let back = parsed.to_config_str();
            let reparsed = KeyCombo::from_config_str(&back).expect("re-parse should succeed");
            assert_eq!(parsed, reparsed, "round-trip failed for {s}");
        }
    }

    #[test]
    fn parse_plus_key() {
        let combo = KeyCombo::from_config_str("ctrl+plus").expect("ctrl+plus should parse");
        assert_eq!(combo.key, Key::Char('+'));
        assert!(combo.mods.contains(KeyModifiers::CTRL));
        assert_eq!(combo.to_config_str(), "ctrl+plus");
    }

    #[test]
    fn uppercase_char_normalized_to_lowercase_plus_shift() {
        let combo = KeyCombo::from_config_str("C").expect("uppercase C should parse");
        assert_eq!(combo.key, Key::Char('c'));
        assert!(combo.mods.contains(KeyModifiers::SHIFT));
    }

    #[test]
    fn uppercase_char_with_explicit_shift_matches() {
        let a = KeyCombo::from_config_str("shift+C").expect("shift+C should parse");
        let b = KeyCombo::from_config_str("shift+c").expect("shift+c should parse");
        assert_eq!(a, b);
    }
}
