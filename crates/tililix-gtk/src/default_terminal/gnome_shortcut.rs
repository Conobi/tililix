//! GNOME backend: a custom keybinding that runs `xdg-terminal-exec` on Ctrl+Alt+T, so the key
//! opens whatever the default terminal is. It rides on the `xdg` backend and never makes a desktop
//! "supported" on its own. All logic runs on [`Gnome`], whose schemas and settings backend are
//! injected, so tests never touch dconf.

use gio::prelude::*;
use glib::translate::IntoGlib;
use tililix_core::default_terminal::State;
use tililix_i18n::pgettext;

use super::env::Env;
use super::{Backend, BackendStatus, Error};

const MEDIA_KEYS: &str = "org.gnome.settings-daemon.plugins.media-keys";
const CUSTOM: &str = "org.gnome.settings-daemon.plugins.media-keys.custom-keybinding";
const DEFAULT_APPS: &str = "org.gnome.desktop.default-applications.terminal";
/// Schemas other than media-keys whose every key may hold an accelerator; each only if installed.
const OTHER_SCHEMAS: [&str; 4] = [
    "org.gnome.shell.keybindings",
    "org.gnome.desktop.wm.keybindings",
    "org.gnome.mutter.keybindings",
    "org.gnome.mutter.wayland.keybindings",
];
const LIST_KEY: &str = "custom-keybindings";
/// Present only on Ubuntu's patched gnome-settings-daemon, which already binds Ctrl+Alt+T.
const TERMINAL_KEY: &str = "terminal";
/// Our own slot: a fixed path makes detection and undo exact and leaves `customN` alone.
const SLOT_PATH: &str = "/org/gnome/settings-daemon/plugins/media-keys/custom-keybindings/tililix/";
const COMMAND: &str = "xdg-terminal-exec";
const BINDING: &str = "<Control><Alt>t";

/// The slot's name in GNOME Settings, translated when written. Never used to recognise the slot
/// (only command and binding do), so a later language change leaves it ours.
fn shortcut_name() -> String {
    // Translators: [label] GNOME Settings › Keyboard › Custom Shortcuts. Name of the shortcut that opens the default terminal. Max 30 chars.
    pgettext("gnome-shortcut", "Terminal")
}

/// A parsed accelerator: lowercase keyval and the modifier bits that matter.
pub(super) type Accel = (u32, u32);
/// Turns accelerator text into an [`Accel`]; `None` when it names no key.
pub(super) type Parser = fn(&str) -> Option<Accel>;

/// GTK's parse of `text`, normalised: the key lowercased and only Shift, Control, Alt, Super,
/// Meta and Hyper kept, so `<Primary><Alt>t` and `<Ctrl><Alt>T` compare equal. Needs GTK
/// initialised on the main thread.
pub(super) fn parse_accel(text: &str) -> Option<Accel> {
    let keep = gdk4::ModifierType::SHIFT_MASK
        | gdk4::ModifierType::CONTROL_MASK
        | gdk4::ModifierType::ALT_MASK
        | gdk4::ModifierType::SUPER_MASK
        | gdk4::ModifierType::META_MASK
        | gdk4::ModifierType::HYPER_MASK;
    let (key, mods) = gtk4::accelerator_parse(text)?;
    let key = key.to_lower().into_glib();
    // An empty string parses to "no key"; it is no accelerator.
    (key != 0).then(|| (key, (mods & keep).bits()))
}

/// Every string a key holds: one for type `s`, all for `as`, none for any other type.
fn strings_of(value: &glib::Variant) -> Vec<String> {
    value
        .get::<String>()
        .map(|s| vec![s])
        .or_else(|| value.get::<Vec<String>>())
        .unwrap_or_default()
}

/// Whether `key` of `settings` holds Ctrl+Alt+T (a string or a list of strings); a missing
/// key counts as no.
pub(super) fn binds_ctrl_alt_t(settings: &gio::Settings, key: &str, parse: Parser) -> bool {
    let present = settings
        .settings_schema()
        .is_some_and(|schema| schema.has_key(key));
    let wanted = parse(BINDING);
    present
        && wanted.is_some()
        && strings_of(&settings.value(key))
            .iter()
            .any(|text| parse(text) == wanted)
}

/// Whether `path` can be handed to GSettings, which aborts on a malformed one.
fn valid_path(path: &str) -> bool {
    path.len() > 1 && path.starts_with('/') && path.ends_with('/') && !path.contains("//")
}

/// The GNOME settings the backend reads and writes.
pub(super) struct Gnome {
    media: gio::Settings,
    media_schema: gio::SettingsSchema,
    /// The relocatable schema each custom binding is opened with.
    custom: gio::SettingsSchema,
    others: Vec<gio::Settings>,
    default_apps: Option<gio::Settings>,
    /// `None` is dconf; tests give a memory backend.
    backend: Option<gio::SettingsBackend>,
    parse: Parser,
    /// Whether `key` of a settings object accepts writes; `is_writable` outside tests, which
    /// cannot lock a memory backend.
    writable: fn(&gio::Settings, &str) -> bool,
}

impl Gnome {
    /// The settings found in `source`; `None` unless media-keys has `custom-keybindings` and
    /// the relocatable custom-binding schema has its three keys. GSettings aborts on a missing
    /// schema or key, so everything is checked before it is opened.
    pub(super) fn open(
        source: &gio::SettingsSchemaSource,
        recursive: bool,
        backend: Option<gio::SettingsBackend>,
        parse: Parser,
    ) -> Option<Gnome> {
        let media_schema = source.lookup(MEDIA_KEYS, recursive)?;
        let custom = source.lookup(CUSTOM, recursive)?;
        let usable = media_schema.path().is_some()
            && media_schema.has_key(LIST_KEY)
            && custom.path().is_none()
            && ["name", "command", "binding"]
                .iter()
                .all(|key| custom.has_key(key));
        if !usable {
            return None;
        }
        let open_fixed = |id: &str, key: Option<&str>| {
            let schema = source.lookup(id, recursive)?;
            let fits = schema.path().is_some() && key.is_none_or(|key| schema.has_key(key));
            fits.then(|| gio::Settings::new_full(&schema, backend.as_ref(), None))
        };
        Some(Gnome {
            media: gio::Settings::new_full(&media_schema, backend.as_ref(), None),
            media_schema,
            custom,
            others: OTHER_SCHEMAS
                .iter()
                .filter_map(|id| open_fixed(id, None))
                .collect(),
            default_apps: open_fixed(DEFAULT_APPS, Some("exec")),
            backend,
            parse,
            writable: |settings, key| settings.is_writable(key),
        })
    }

    /// [`Gnome::open`] on the installed schemas and dconf, parsing with GTK.
    fn open_real() -> Option<Gnome> {
        Gnome::open(
            &gio::SettingsSchemaSource::default()?,
            true,
            None,
            parse_accel,
        )
    }

    /// The custom binding stored at `path`, which must pass [`valid_path`].
    fn custom_at(&self, path: &str) -> gio::Settings {
        gio::Settings::new_full(&self.custom, self.backend.as_ref(), Some(path))
    }

    fn slot(&self) -> gio::Settings {
        self.custom_at(SLOT_PATH)
    }

    /// The paths of `custom-keybindings`, in order.
    fn listed(&self) -> Vec<String> {
        self.media
            .strv(LIST_KEY)
            .iter()
            .map(|path| path.to_string())
            .collect()
    }

    /// Whether our slot holds exactly what we write.
    fn slot_is_ours(&self) -> bool {
        let slot = self.slot();
        slot.string("command") == COMMAND && slot.string("binding") == BINDING
    }

    /// Ubuntu: its own `terminal` key is on Ctrl+Alt+T and the default-terminal `exec` is
    /// `xdg-terminal-exec`, so the key already opens whatever the default terminal is.
    pub(super) fn follows_on_ubuntu(&self) -> bool {
        self.media_schema.has_key(TERMINAL_KEY)
            && binds_ctrl_alt_t(&self.media, TERMINAL_KEY, self.parse)
            && self
                .default_apps
                .as_ref()
                .is_some_and(|apps| apps.string("exec") == COMMAND)
    }

    /// Whether another binding already holds Ctrl+Alt+T: any custom binding other than our own
    /// slot while it holds our values, any string or string-list key of media-keys, and any key
    /// of the shell, window-manager and mutter keybinding schemas that exist.
    fn key_taken(&self) -> bool {
        let Some(wanted) = (self.parse)(BINDING) else {
            return true;
        };
        let holds = |settings: &gio::Settings, key: &str| {
            strings_of(&settings.value(key))
                .iter()
                .any(|text| (self.parse)(text) == Some(wanted))
        };
        let custom_taken = self.listed().iter().any(|path| {
            let ours = path == SLOT_PATH && self.slot_is_ours();
            !ours && valid_path(path) && holds(&self.custom_at(path), "binding")
        });
        custom_taken
            || self
                .media_schema
                .list_keys()
                .iter()
                .filter(|key| key.as_str() != LIST_KEY)
                .any(|key| holds(&self.media, key))
            || self.others.iter().any(|settings| {
                settings
                    .settings_schema()
                    .is_some_and(|schema| schema.list_keys().iter().any(|key| holds(settings, key)))
            })
    }

    /// Whether the list and every key of our slot accept writes; a locked-down dconf does not.
    fn unlocked(&self) -> bool {
        let slot = self.slot();
        (self.writable)(&self.media, LIST_KEY)
            && ["name", "command", "binding"]
                .iter()
                .all(|key| (self.writable)(&slot, key))
    }

    /// `Some` when the shortcut can be written or is already ours: no Ubuntu `terminal` key,
    /// Ctrl+Alt+T free (or already on our slot) and dconf not locked. A listed slot at our path
    /// holding anything else is never taken over.
    pub(super) fn status(&self) -> Option<BackendStatus> {
        if !self.unlocked() {
            return None;
        }
        let listed = self.listed().iter().any(|path| path == SLOT_PATH);
        let available = if listed {
            self.slot_is_ours()
        } else {
            !self.media_schema.has_key(TERMINAL_KEY) && !self.key_taken()
        };
        available.then_some(BackendStatus {
            backend: Backend::GnomeShortcut,
            is_tililix: listed,
            current_id: None,
        })
    }

    /// Records that the slot is ours to remove, when it is not in the list yet.
    fn capture(&self, state: &mut State) {
        state.gnome_shortcut = !self.listed().iter().any(|path| path == SLOT_PATH);
    }

    /// Writes the slot, appends it to the list when absent (other entries untouched) and reads
    /// everything back. The slot keys go first, so the daemon never sees a half-made binding.
    fn apply(&self) -> Result<(), Error> {
        let mut list = self.listed();
        let listed = list.iter().any(|path| path == SLOT_PATH);
        if listed && self.slot_is_ours() {
            return Ok(());
        }
        if self.status().is_none() {
            return Err(Error::Io("Ctrl+Alt+T is not available".into()));
        }
        let slot = self.slot();
        let io = |e: glib::BoolError| Error::Io(e.to_string());
        let name = shortcut_name();
        slot.set_string("name", &name).map_err(io)?;
        slot.set_string("command", COMMAND).map_err(io)?;
        slot.set_string("binding", BINDING).map_err(io)?;
        if !listed {
            list.push(SLOT_PATH.to_owned());
            let refs: Vec<&str> = list.iter().map(String::as_str).collect();
            self.media.set_strv(LIST_KEY, refs).map_err(io)?;
        }
        gio::Settings::sync();
        let stuck = self.listed() == list && slot.string("name") == name && self.slot_is_ours();
        if stuck {
            Ok(())
        } else {
            Err(Error::Verify(Backend::GnomeShortcut))
        }
    }

    /// Takes our slot out of the list and resets its keys, but only while it is still what we
    /// wrote. A slot the user edited is left alone, and so is one not in the list whose values
    /// are not ours; a half-written slot (some keys unset, the rest ours, not listed) is cleaned.
    fn remove(&self) -> Result<(), Error> {
        let list = self.listed();
        let listed = list.iter().any(|path| path == SLOT_PATH);
        let slot = self.slot();
        let ours = |key: &str, wanted: &str| {
            slot.user_value(key)
                .and_then(|v| v.get::<String>())
                .is_some_and(|v| v == wanted)
        };
        let unset = |key: &str| slot.user_value(key).is_none();
        let owned = if listed {
            ours("command", COMMAND) && ours("binding", BINDING)
        } else {
            (unset("command") || ours("command", COMMAND))
                && (unset("binding") || ours("binding", BINDING))
        };
        if !owned {
            return Ok(());
        }
        if listed {
            let kept: Vec<&str> = list
                .iter()
                .map(String::as_str)
                .filter(|path| *path != SLOT_PATH)
                .collect();
            self.media
                .set_strv(LIST_KEY, kept)
                .map_err(|e| Error::Io(e.to_string()))?;
        }
        for key in ["name", "command", "binding"] {
            slot.reset(key);
        }
        gio::Settings::sync();
        Ok(())
    }

    /// Puts back what `state` captured: nothing unless it records that we added the slot.
    fn rollback(&self, state: &State) -> Result<(), Error> {
        if state.gnome_shortcut {
            self.remove()
        } else {
            Ok(())
        }
    }
}

/// `Some` when the shortcut applies here: real GNOME settings in use, the `xdg` backend
/// available, a `GNOME` desktop token, and [`Gnome::status`].
pub(crate) async fn probe(env: &Env, xdg_available: bool) -> Option<BackendStatus> {
    gate(env, xdg_available)
        .then(Gnome::open_real)
        .flatten()?
        .status()
}

/// The conditions outside the schemas: real settings in use, `xdg` available, a `GNOME` token.
fn gate(env: &Env, xdg_available: bool) -> bool {
    env.system_settings && xdg_available && env.tokens().iter().any(|t| t == "GNOME")
}

/// Whether the GNOME schemas are installed and real settings are in use, whatever the desktop
/// or `xdg-terminal-exec` say: Restore must still be able to take our slot out.
pub(crate) fn restorable(env: &Env) -> bool {
    env.system_settings && Gnome::open_real().is_some()
}

/// Whether Ctrl+Alt+T already opens the default terminal through Ubuntu's own binding.
pub(crate) fn follows_on_ubuntu(env: &Env) -> bool {
    env.system_settings && Gnome::open_real().is_some_and(|gnome| gnome.follows_on_ubuntu())
}

fn vanished() -> Error {
    Error::Io("the GNOME shortcut settings vanished".into())
}

/// Notes in `state` whether the slot is absent now.
pub(crate) async fn capture(_env: &Env, state: &mut State) -> Result<(), Error> {
    Gnome::open_real().ok_or_else(vanished)?.capture(state);
    Ok(())
}

/// Writes the shortcut and reads it back.
pub(crate) async fn apply(_env: &Env) -> Result<(), Error> {
    Gnome::open_real().ok_or_else(vanished)?.apply()
}

/// Removes the slot when `state` says we added it.
pub(crate) async fn rollback(_env: &Env, state: &State) -> Result<(), Error> {
    Gnome::open_real().ok_or_else(vanished)?.rollback(state)
}

/// Restore with no state file: removes the slot while it is still ours.
pub(crate) async fn restore_default(_env: &Env) -> Result<(), Error> {
    Gnome::open_real().ok_or_else(vanished)?.remove()
}

#[cfg(test)]
mod tests;
