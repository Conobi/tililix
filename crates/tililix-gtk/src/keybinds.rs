//! GDK-to-KeyCombo adapter and application keybind table accessor.
//!
//! Bridges GTK4 key events to the platform-agnostic [`KeyCombo`] type defined
//! in `tililix-core`, and provides a process-wide singleton [`KeybindTable`]
//! initialised with default bindings on first access. Menus and tooltips take
//! their shortcut hints from that table through [`display_combo`].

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

/// The combo the live table shows as `action`'s shortcut hint; `None` when
/// the action is unbound or bound only to a key GTK cannot name.
pub(crate) fn display_combo(action: &str) -> Option<KeyCombo> {
    let combo = keybinds().display_combo(action)?;
    (!to_gtk_accelerator(&combo).is_empty()).then_some(combo)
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

/// Looks a key press up layout-aware, so a shortcut naming a character
/// fires from whichever key types it in the active layout.
///
/// `exact` (the combo as produced) always wins, so no binding changes meaning.
/// When it is unbound and names a character:
/// - Shift held: only that character without Shift is tried (Shift picked the
///   character, so Ctrl+Shift+`=` typing `+` fires `ctrl+plus`, AZERTY
///   Ctrl+Shift+`à` typing `0` fires `ctrl+0`). Another level is never tried,
///   so US Ctrl+Shift+`-` (`_`, Emacs undo) never becomes `ctrl+minus`. A
///   cased letter keeps its Shift: there Shift is a modifier, not a level.
/// - Shift not held: the first bound of `others`, the characters the same
///   physical key types at its other levels in the event's layout (AZERTY
///   Ctrl+`à` fires `ctrl+0`, Alt+`&` fires `alt+1`).
///
/// `others` is only read in the second case. `None` leaves the key to the
/// terminal unchanged.
pub(crate) fn lookup_layout_aware<T>(
    exact: KeyCombo,
    others: impl FnOnce() -> Vec<Key>,
    lookup: impl Fn(&KeyCombo) -> Option<T>,
) -> Option<T> {
    if let Some(found) = lookup(&exact) {
        return Some(found);
    }
    // Named keys mean the same thing in every layout.
    let Key::Char(ch) = exact.key else {
        return None;
    };
    if exact.mods.contains(KeyModifiers::SHIFT) {
        let cased = ch.to_lowercase().ne(ch.to_uppercase());
        if cased || ch == '\0' {
            return None;
        }
        let mods = [KeyModifiers::CTRL, KeyModifiers::ALT, KeyModifiers::SUPER]
            .into_iter()
            .filter(|m| exact.mods.contains(*m))
            .fold(KeyModifiers::NONE, |all, m| all | m);
        return lookup(&KeyCombo { mods, ..exact });
    }
    others()
        .into_iter()
        .filter(|key| *key != Key::Char('\0') && *key != exact.key)
        .find_map(|key| lookup(&KeyCombo { key, ..exact }))
}

/// The keys `keycode` types in `layout` (the event's group), in level order;
/// empty when the display has no keymap entry for it.
pub(crate) fn layout_keys(display: &gdk4::Display, keycode: u32, layout: u32) -> Vec<Key> {
    use gdk4::prelude::DisplayExtManual;
    let Some(mut entries) = display.map_keycode(keycode) else {
        return Vec::new();
    };
    entries.retain(|(entry, _)| u32::try_from(entry.group()).is_ok_and(|g| g == layout));
    entries.sort_by_key(|(entry, _)| entry.level());
    entries
        .into_iter()
        .map(|(_, keyval)| gdk_keyval_to_key(keyval))
        .collect()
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
    // The keypad's navigation keys shortcut like their main-block twins, as
    // the tab view's own shortcuts did. Lookup only: the terminal encodes
    // keypad keys for programs by itself.
    if keyval == GdkKey::Tab || keyval == GdkKey::KP_Tab {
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
    if keyval == GdkKey::Home || keyval == GdkKey::KP_Home {
        return Key::Named(NamedKey::Home);
    }
    if keyval == GdkKey::End || keyval == GdkKey::KP_End {
        return Key::Named(NamedKey::End);
    }
    if keyval == GdkKey::Page_Up || keyval == GdkKey::KP_Page_Up {
        return Key::Named(NamedKey::PageUp);
    }
    if keyval == GdkKey::Page_Down || keyval == GdkKey::KP_Page_Down {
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
/// Feeds GTK's accelerator parsing for keycaps and in-menu shortcuts.
/// Returns an empty string for the `'\0'` sentinel (unknown keys).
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
        // Keysym names: GTK reads a bare `=`, `-` or `.` as no key at all.
        Key::Char('=') => result.push_str("equal"),
        Key::Char('-') => result.push_str("minus"),
        Key::Char('.') => result.push_str("period"),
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

    fn ch(c: char, mods: KeyModifiers) -> KeyCombo {
        KeyCombo {
            key: Key::Char(c),
            mods,
        }
    }

    /// The action `exact` resolves to in the default table, the key typing
    /// `others` at its other levels.
    fn resolve(exact: KeyCombo, others: &[char]) -> Option<String> {
        let table = KeybindTable::defaults();
        let others = others.iter().map(|c| Key::Char(*c)).collect();
        lookup_layout_aware(
            exact,
            || others,
            |combo| table.lookup(combo).map(|bound| bound.action.clone()),
        )
    }

    #[test]
    fn keypad_navigation_keys_shortcut_like_their_main_block_twins() {
        for (keypad, main) in [
            (GdkKey::KP_Tab, GdkKey::Tab),
            (GdkKey::KP_Home, GdkKey::Home),
            (GdkKey::KP_End, GdkKey::End),
            (GdkKey::KP_Page_Up, GdkKey::Page_Up),
            (GdkKey::KP_Page_Down, GdkKey::Page_Down),
        ] {
            assert_eq!(gdk_keyval_to_key(keypad), gdk_keyval_to_key(main));
        }
        // Alt+keypad digit already resolves to the digit.
        assert_eq!(gdk_keyval_to_key(GdkKey::KP_1), Key::Char('1'));
    }

    #[test]
    fn azerty_s_a_grave_zero_key_resets_the_zoom() {
        // Level 0 `à`, level 1 `0`, AltGr `@`.
        assert_eq!(
            resolve(ch('à', KeyModifiers::CTRL), &['à', '0', '@']).as_deref(),
            Some("terminal.zoom-normal")
        );
        // Shifted, the key types `0` itself.
        assert_eq!(
            resolve(
                ch('0', KeyModifiers::CTRL | KeyModifiers::SHIFT),
                &['à', '0', '@']
            )
            .as_deref(),
            Some("terminal.zoom-normal")
        );
        // The `&`/`1` key: Alt+1 switches to the first tab.
        let alt_one = KeybindTable::defaults()
            .lookup(&ch('1', KeyModifiers::ALT))
            .map(|bound| bound.action.clone());
        assert!(alt_one.is_some());
        assert_eq!(resolve(ch('&', KeyModifiers::ALT), &['&', '1']), alt_one);
    }

    #[test]
    fn a_shifted_plus_zooms_in_as_ctrl_plus() {
        // US `=`/`+` key with Shift: `plus` plus Shift, bound only as ctrl+plus / ctrl+equal.
        assert_eq!(
            resolve(
                ch('+', KeyModifiers::CTRL | KeyModifiers::SHIFT),
                &['=', '+']
            )
            .as_deref(),
            Some("terminal.zoom-in")
        );
    }

    #[test]
    fn shift_never_reaches_another_level_s_binding() {
        // US Ctrl+Shift+`-` types `_` (readline/Emacs undo), not a zoom out.
        assert_eq!(
            resolve(
                ch('_', KeyModifiers::CTRL | KeyModifiers::SHIFT),
                &['-', '_']
            ),
            None
        );
        // US Alt+Shift+1 types `!`, which stays with the shell.
        assert_eq!(
            resolve(
                ch('!', KeyModifiers::ALT | KeyModifiers::SHIFT),
                &['1', '!']
            ),
            None
        );
    }

    #[test]
    fn a_shifted_letter_keeps_its_shift() {
        let mut table = KeybindTable::defaults();
        table.bind(
            ch('a', KeyModifiers::CTRL),
            "terminal.copy",
            tililix_core::ConsumptionMode::Consumed,
        );
        let found = lookup_layout_aware(
            ch('a', KeyModifiers::CTRL | KeyModifiers::SHIFT),
            Vec::new,
            |combo| table.lookup(combo).map(|bound| bound.action.clone()),
        );
        assert_eq!(found, None);
    }

    #[test]
    fn an_exact_match_wins_over_the_key_s_other_levels() {
        let called = std::cell::Cell::new(false);
        let table = KeybindTable::defaults();
        let found = lookup_layout_aware(
            ch('=', KeyModifiers::CTRL),
            || {
                called.set(true);
                vec![Key::Char('0')]
            },
            |combo| table.lookup(combo).map(|bound| bound.action.clone()),
        );
        assert_eq!(found.as_deref(), Some("terminal.zoom-in"));
        assert!(!called.get(), "the keymap was read for a bound combo");
    }

    #[test]
    fn a_key_with_no_bound_level_stays_with_the_terminal() {
        assert_eq!(resolve(ch('é', KeyModifiers::CTRL), &['é', '2', '~']), None);
        assert_eq!(resolve(ch('x', KeyModifiers::CTRL), &[]), None);
    }

    #[test]
    fn named_keys_never_fall_back_to_other_levels() {
        let table = KeybindTable::defaults();
        let exact = KeyCombo {
            key: Key::Named(NamedKey::F12),
            mods: KeyModifiers::CTRL,
        };
        let found = lookup_layout_aware(
            exact,
            || vec![Key::Char('0')],
            |combo| table.lookup(combo).map(|bound| bound.action.clone()),
        );
        assert_eq!(found, None);
    }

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
        for (c, accel) in [
            ('=', "<Ctrl>equal"),
            ('-', "<Ctrl>minus"),
            ('.', "<Ctrl>period"),
            ('0', "<Ctrl>0"),
        ] {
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
