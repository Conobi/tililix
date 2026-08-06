//! GDK-to-KeyCombo adapter and application keybind table accessor.
//!
//! Bridges GTK4 key events to the platform-agnostic [`KeyCombo`] type defined
//! in `tililix-core`, and provides a process-wide singleton [`KeybindTable`]
//! initialised with default bindings on first access.

use std::sync::Mutex;

use gdk4::Key as GdkKey;
use gdk4::ModifierType;
use tililix_core::{Key, KeyCombo, KeyModifiers, KeybindTable, NamedKey};

static KEYBINDS: Mutex<Option<KeybindTable>> = Mutex::new(None);

/// Returns a lock guard to the application keybind table.
///
/// Initializes with defaults on first access. All access happens on the GTK
/// main thread, so the mutex never contends.
pub(crate) fn keybinds() -> std::sync::MutexGuard<'static, Option<KeybindTable>> {
    let mut guard = KEYBINDS
        .lock()
        .expect("keybind mutex should not be poisoned");
    if guard.is_none() {
        *guard = Some(KeybindTable::defaults());
    }
    guard
}

/// Rebuilds the keybind table from defaults plus config overrides.
///
/// Called on config hot-reload when `ConfigChange::KEYBINDINGS` is set.
#[allow(dead_code)]
pub(crate) fn reload_keybinds(overrides: &std::collections::HashMap<String, String>) {
    let mut guard = KEYBINDS
        .lock()
        .expect("keybind mutex should not be poisoned");
    let table = guard.get_or_insert_with(KeybindTable::defaults);
    table.rebuild_with_overrides(overrides);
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
