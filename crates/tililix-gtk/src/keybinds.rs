//! GDK-to-KeyCombo adapter and application keybind table accessor.
//!
//! Bridges GTK4 key events to the platform-agnostic [`KeyCombo`] type defined
//! in `tililix-core`, and provides a process-wide singleton [`KeybindTable`]
//! initialised with default bindings on first access.

use std::sync::{LazyLock, Mutex, MutexGuard};

use gdk4::Key as GdkKey;
use gdk4::ModifierType;
use tililix_core::{Key, KeyCombo, KeyModifiers, KeybindTable, NamedKey};

static KEYBINDS: LazyLock<Mutex<KeybindTable>> =
    LazyLock::new(|| Mutex::new(KeybindTable::defaults()));

/// Returns a lock guard to the application keybind table.
///
/// Initialized with defaults on first access. All access happens on the GTK
/// main thread, so the mutex never contends.
pub(crate) fn keybinds() -> MutexGuard<'static, KeybindTable> {
    KEYBINDS
        .lock()
        .expect("keybind mutex should not be poisoned")
}

/// Rebuilds the keybind table from defaults plus config overrides.
///
/// Called on config hot-reload when `ConfigChange::KEYBINDINGS` is set.
pub(crate) fn reload_keybinds(overrides: &std::collections::HashMap<String, String>) {
    let mut guard = KEYBINDS
        .lock()
        .expect("keybind mutex should not be poisoned");
    guard.rebuild_with_overrides(overrides);
}

/// Converts a GDK key event into a layout-independent [`KeyCombo`].
///
/// Normalizes: lowercase letter keyvals (keeps SHIFT in modifiers),
/// collapses left/right modifier variants, strips NumLock/CapsLock.
pub(crate) fn key_combo_from_gdk(keyval: GdkKey, state: ModifierType) -> KeyCombo {
    let mods = gdk_mods_to_key_modifiers(state);
    let key = gdk_keyval_to_key(keyval);
    KeyCombo { key, mods }
}

/// Map GDK modifier state to [`KeyModifiers`], ignoring NumLock and CapsLock.
fn gdk_mods_to_key_modifiers(state: ModifierType) -> KeyModifiers {
    let mut mods = KeyModifiers::NONE;

    if state.contains(ModifierType::CONTROL_MASK) {
        mods = mods | KeyModifiers::CTRL;
    }
    if state.contains(ModifierType::SHIFT_MASK) {
        mods = mods | KeyModifiers::SHIFT;
    }
    if state.contains(ModifierType::ALT_MASK) {
        mods = mods | KeyModifiers::ALT;
    }
    if state.contains(ModifierType::SUPER_MASK) {
        mods = mods | KeyModifiers::SUPER;
    }
    // MOD2_MASK (NumLock) and LOCK_MASK (CapsLock) are intentionally ignored.

    mods
}

/// Map a GDK keyval to the core [`Key`] type.
///
/// Named keys are matched first; character keys fall through to
/// `keyval.to_unicode()` with ASCII uppercase normalised to lowercase
/// (SHIFT is tracked in modifiers, not in the key value).
fn gdk_keyval_to_key(keyval: GdkKey) -> Key {
    // Named keys ---------------------------------------------------------
    if keyval == GdkKey::Tab {
        return Key::Named(NamedKey::Tab);
    }
    if keyval == GdkKey::ISO_Left_Tab {
        return Key::Named(NamedKey::IsoLeftTab);
    }
    if keyval == GdkKey::Escape {
        return Key::Named(NamedKey::Escape);
    }
    if keyval == GdkKey::Return {
        return Key::Named(NamedKey::Return);
    }
    if keyval == GdkKey::BackSpace {
        return Key::Named(NamedKey::Backspace);
    }
    if keyval == GdkKey::Delete {
        return Key::Named(NamedKey::Delete);
    }
    if keyval == GdkKey::Insert {
        return Key::Named(NamedKey::Insert);
    }
    if keyval == GdkKey::Home {
        return Key::Named(NamedKey::Home);
    }
    if keyval == GdkKey::End {
        return Key::Named(NamedKey::End);
    }
    if keyval == GdkKey::Page_Up {
        return Key::Named(NamedKey::PageUp);
    }
    if keyval == GdkKey::Page_Down {
        return Key::Named(NamedKey::PageDown);
    }
    if keyval == GdkKey::Up {
        return Key::Named(NamedKey::Up);
    }
    if keyval == GdkKey::Down {
        return Key::Named(NamedKey::Down);
    }
    if keyval == GdkKey::Left {
        return Key::Named(NamedKey::Left);
    }
    if keyval == GdkKey::Right {
        return Key::Named(NamedKey::Right);
    }

    // Function keys ------------------------------------------------------
    if keyval == GdkKey::F1 {
        return Key::Named(NamedKey::F1);
    }
    if keyval == GdkKey::F2 {
        return Key::Named(NamedKey::F2);
    }
    if keyval == GdkKey::F3 {
        return Key::Named(NamedKey::F3);
    }
    if keyval == GdkKey::F4 {
        return Key::Named(NamedKey::F4);
    }
    if keyval == GdkKey::F5 {
        return Key::Named(NamedKey::F5);
    }
    if keyval == GdkKey::F6 {
        return Key::Named(NamedKey::F6);
    }
    if keyval == GdkKey::F7 {
        return Key::Named(NamedKey::F7);
    }
    if keyval == GdkKey::F8 {
        return Key::Named(NamedKey::F8);
    }
    if keyval == GdkKey::F9 {
        return Key::Named(NamedKey::F9);
    }
    if keyval == GdkKey::F10 {
        return Key::Named(NamedKey::F10);
    }
    if keyval == GdkKey::F11 {
        return Key::Named(NamedKey::F11);
    }
    if keyval == GdkKey::F12 {
        return Key::Named(NamedKey::F12);
    }

    // Character keys -----------------------------------------------------
    match keyval.to_unicode() {
        Some(ch) if ch != '\0' => {
            // Normalise uppercase ASCII to lowercase — SHIFT is tracked in modifiers.
            let normalised = if ch.is_ascii_uppercase() {
                ch.to_ascii_lowercase()
            } else {
                ch
            };
            Key::Char(normalised)
        }
        // Bare modifier press, unknown key, or '\0' — produce a sentinel
        // that will never match any binding.
        _ => Key::Char('\0'),
    }
}

/// Converts a [`KeyCombo`] to GTK accelerator format (e.g. `"<Ctrl><Shift>c"`).
///
/// Used by the shortcuts window to display keybindings. Returns an empty
/// string for the `'\0'` sentinel (unknown keys).
pub(crate) fn to_gtk_accelerator(combo: &KeyCombo) -> String {
    let mut result = String::new();

    if combo.mods.contains(KeyModifiers::CTRL) {
        result.push_str("<Ctrl>");
    }
    if combo.mods.contains(KeyModifiers::SHIFT) {
        result.push_str("<Shift>");
    }
    if combo.mods.contains(KeyModifiers::ALT) {
        result.push_str("<Alt>");
    }
    if combo.mods.contains(KeyModifiers::SUPER) {
        result.push_str("<Super>");
    }

    match combo.key {
        Key::Char('\0') => return String::new(),
        Key::Char(' ') => result.push_str("space"),
        Key::Char('+') => result.push_str("plus"),
        // Keysym names: GTK reads a bare `=` or `-` as no key at all.
        Key::Char('=') => result.push_str("equal"),
        Key::Char('-') => result.push_str("minus"),
        Key::Char(c) => result.push(c),
        Key::Named(named) => result.push_str(named_key_to_gtk(named)),
    }

    result
}

/// Maps a [`NamedKey`] to its GTK accelerator string.
///
/// `NamedKey` is `#[non_exhaustive]`, so this match needs a wildcard arm even
/// though every current variant is covered; adding a variant in `tililix-core`
/// without updating this function panics here instead of silently rendering
/// an incomplete accelerator.
fn named_key_to_gtk(key: NamedKey) -> &'static str {
    match key {
        NamedKey::Tab => "Tab",
        NamedKey::IsoLeftTab => "ISO_Left_Tab",
        NamedKey::Escape => "Escape",
        NamedKey::Return => "Return",
        NamedKey::Backspace => "BackSpace",
        NamedKey::Delete => "Delete",
        NamedKey::Insert => "Insert",
        NamedKey::Home => "Home",
        NamedKey::End => "End",
        NamedKey::PageUp => "Page_Up",
        NamedKey::PageDown => "Page_Down",
        NamedKey::Up => "Up",
        NamedKey::Down => "Down",
        NamedKey::Left => "Left",
        NamedKey::Right => "Right",
        NamedKey::F1 => "F1",
        NamedKey::F2 => "F2",
        NamedKey::F3 => "F3",
        NamedKey::F4 => "F4",
        NamedKey::F5 => "F5",
        NamedKey::F6 => "F6",
        NamedKey::F7 => "F7",
        NamedKey::F8 => "F8",
        NamedKey::F9 => "F9",
        NamedKey::F10 => "F10",
        NamedKey::F11 => "F11",
        NamedKey::F12 => "F12",
        _ => unreachable!("all NamedKey variants are covered above"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accelerator_ctrl_shift_c() {
        let combo = KeyCombo {
            key: Key::Char('c'),
            mods: KeyModifiers::CTRL | KeyModifiers::SHIFT,
        };
        assert_eq!(to_gtk_accelerator(&combo), "<Ctrl><Shift>c");
    }

    #[test]
    fn accelerator_alt_arrow() {
        let combo = KeyCombo {
            key: Key::Named(NamedKey::Up),
            mods: KeyModifiers::ALT,
        };
        assert_eq!(to_gtk_accelerator(&combo), "<Alt>Up");
    }

    #[test]
    fn accelerator_f12_no_mods() {
        let combo = KeyCombo {
            key: Key::Named(NamedKey::F12),
            mods: KeyModifiers::NONE,
        };
        assert_eq!(to_gtk_accelerator(&combo), "F12");
    }

    #[test]
    fn accelerator_space() {
        let combo = KeyCombo {
            key: Key::Char(' '),
            mods: KeyModifiers::CTRL,
        };
        assert_eq!(to_gtk_accelerator(&combo), "<Ctrl>space");
    }

    #[test]
    fn accelerator_plus() {
        let combo = KeyCombo {
            key: Key::Char('+'),
            mods: KeyModifiers::CTRL,
        };
        assert_eq!(to_gtk_accelerator(&combo), "<Ctrl>plus");
    }

    #[test]
    fn accelerator_punctuation_uses_keysym_names() {
        for (c, accel) in [('=', "<Ctrl>equal"), ('-', "<Ctrl>minus"), ('0', "<Ctrl>0")] {
            let combo = KeyCombo {
                key: Key::Char(c),
                mods: KeyModifiers::CTRL,
            };
            assert_eq!(to_gtk_accelerator(&combo), accel);
        }
    }

    #[test]
    fn accelerator_sentinel_returns_empty() {
        let combo = KeyCombo {
            key: Key::Char('\0'),
            mods: KeyModifiers::CTRL,
        };
        assert_eq!(to_gtk_accelerator(&combo), "");
    }

    #[test]
    fn accelerator_page_up() {
        let combo = KeyCombo {
            key: Key::Named(NamedKey::PageUp),
            mods: KeyModifiers::CTRL,
        };
        assert_eq!(to_gtk_accelerator(&combo), "<Ctrl>Page_Up");
    }

    #[test]
    fn accelerator_iso_left_tab() {
        let combo = KeyCombo {
            key: Key::Named(NamedKey::IsoLeftTab),
            mods: KeyModifiers::CTRL | KeyModifiers::SHIFT,
        };
        assert_eq!(to_gtk_accelerator(&combo), "<Ctrl><Shift>ISO_Left_Tab");
    }

    #[test]
    fn accelerator_bare_char() {
        let combo = KeyCombo {
            key: Key::Char('x'),
            mods: KeyModifiers::NONE,
        };
        assert_eq!(to_gtk_accelerator(&combo), "x");
    }
}
