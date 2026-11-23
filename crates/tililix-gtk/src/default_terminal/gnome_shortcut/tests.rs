//! The GNOME shortcut backend over compiled copies of the schemas on a memory backend; the
//! accelerator parser is a stand-in unless a test says otherwise (GTK's needs a display).

use super::super::test_support::{fake_parse, serial, Sandbox};
use super::*;

const OTHER_PATH: &str =
    "/org/gnome/settings-daemon/plugins/media-keys/custom-keybindings/custom0/";
const SECOND_PATH: &str =
    "/org/gnome/settings-daemon/plugins/media-keys/custom-keybindings/custom1/";

fn media_xml(terminal: bool) -> String {
    let terminal = if terminal {
        r#"<key name="terminal" type="as"><default>['&lt;Control&gt;&lt;Alt&gt;t']</default>
      <summary>t</summary><description>t</description></key>"#
    } else {
        ""
    };
    format!(
        r#"<schema id="{MEDIA_KEYS}" path="/org/gnome/settings-daemon/plugins/media-keys/">
    <key name="custom-keybindings" type="as"><default>[]</default>
      <summary>c</summary><description>c</description></key>
    <key name="screensaver" type="as"><default>['&lt;Super&gt;l']</default>
      <summary>s</summary><description>s</description></key>
    <key name="help" type="s"><default>''</default>
      <summary>h</summary><description>h</description></key>
    <key name="volume-step" type="i"><default>6</default>
      <summary>v</summary><description>v</description></key>
    {terminal}
  </schema>"#
    )
}

const CUSTOM_XML: &str = r#"<schema id="org.gnome.settings-daemon.plugins.media-keys.custom-keybinding">
    <key name="name" type="s"><default>''</default><summary>n</summary><description>n</description></key>
    <key name="command" type="s"><default>''</default><summary>c</summary><description>c</description></key>
    <key name="binding" type="s"><default>''</default><summary>b</summary><description>b</description></key>
  </schema>"#;

const APPS_XML: &str = r#"<schema id="org.gnome.desktop.default-applications.terminal" path="/org/gnome/desktop/applications/terminal/">
    <key name="exec" type="s"><default>'gnome-terminal'</default><summary>e</summary><description>e</description></key>
  </schema>"#;

/// A keybinding schema with a list, a string and an integer key.
fn keys_xml(id: &str, path: &str) -> String {
    format!(
        r#"<schema id="{id}" path="{path}">
    <key name="one" type="as"><default>[]</default><summary>o</summary><description>o</description></key>
    <key name="two" type="s"><default>''</default><summary>t</summary><description>t</description></key>
    <key name="count" type="i"><default>0</default><summary>c</summary><description>c</description></key>
  </schema>"#
    )
}

/// What the compiled schemas contain.
#[derive(Clone, Copy)]
struct Layout {
    terminal_key: bool,
    other_schemas: bool,
}

const PLAIN: Layout = Layout {
    terminal_key: false,
    other_schemas: true,
};

struct Fixture {
    _dir: Sandbox,
    gnome: Gnome,
    backend: gio::SettingsBackend,
    source: gio::SettingsSchemaSource,
}

/// `None` (and a `SKIPPED:` line) when `glib-compile-schemas` is absent.
fn fixture(name: &str, layout: Layout) -> Option<Fixture> {
    let dir = Sandbox::new(name, "GNOME");
    let mut body = media_xml(layout.terminal_key) + CUSTOM_XML + APPS_XML;
    if layout.other_schemas {
        for (id, path) in [
            (
                "org.gnome.shell.keybindings",
                "/org/gnome/shell/keybindings/",
            ),
            (
                "org.gnome.desktop.wm.keybindings",
                "/org/gnome/desktop/wm/keybindings/",
            ),
            (
                "org.gnome.mutter.keybindings",
                "/org/gnome/mutter/keybindings/",
            ),
            (
                "org.gnome.mutter.wayland.keybindings",
                "/org/gnome/mutter/wayland/keybindings/",
            ),
        ] {
            body += &keys_xml(id, path);
        }
    }
    std::fs::write(
        dir.root.join("test.gschema.xml"),
        format!("<schemalist>{body}</schemalist>"),
    )
    .expect("schema xml");
    let compiled = std::process::Command::new("glib-compile-schemas")
        .arg(&dir.root)
        .status()
        .map(|s| s.success())
        .unwrap_or(false);
    if !compiled {
        println!("SKIPPED: glib-compile-schemas not installed");
        return None;
    }
    let source =
        gio::SettingsSchemaSource::from_directory(&dir.root, None, false).expect("schema source");
    let backend = gio::memory_settings_backend_new();
    let gnome = Gnome::open(&source, false, Some(backend.clone()), fake_parse).expect("open");
    Some(Fixture {
        _dir: dir,
        gnome,
        backend,
        source,
    })
}

impl Fixture {
    /// A handle on a fixed-path schema, sharing the memory store with the backend under test.
    fn settings(&self, id: &str) -> gio::Settings {
        let schema = self.source.lookup(id, false).expect("schema");
        gio::Settings::new_full(&schema, Some(&self.backend), None)
    }

    fn custom(&self, path: &str) -> gio::Settings {
        self.gnome.custom_at(path)
    }

    /// Adds a custom binding at `path` holding `binding`, listed after the others.
    fn add_custom(&self, path: &str, command: &str, binding: &str) {
        let slot = self.custom(path);
        slot.set_string("name", "x").expect("name");
        slot.set_string("command", command).expect("command");
        slot.set_string("binding", binding).expect("binding");
        let mut list = self.gnome.listed();
        list.push(path.to_owned());
        let refs: Vec<&str> = list.iter().map(String::as_str).collect();
        self.gnome.media.set_strv(LIST_KEY, refs).expect("list");
    }

    fn list(&self) -> Vec<String> {
        self.gnome.listed()
    }
}

macro_rules! fixture {
    ($name:expr) => {
        fixture!($name, PLAIN)
    };
    ($name:expr, $layout:expr) => {
        match fixture($name, $layout) {
            Some(fx) => fx,
            None => return,
        }
    };
}

#[test]
fn available_when_nothing_holds_the_key() {
    let _serial = serial();
    let fx = fixture!("gs-free");
    let status = fx.gnome.status().expect("available");
    assert_eq!(status.backend, Backend::GnomeShortcut);
    assert!(!status.is_tililix);
}

#[test]
fn a_terminal_key_means_the_desktop_has_its_own_shortcut() {
    let _serial = serial();
    let fx = fixture!(
        "gs-ubuntu",
        Layout {
            terminal_key: true,
            ..PLAIN
        }
    );
    assert!(fx.gnome.status().is_none(), "Ubuntu keeps its own key");
}

#[test]
fn schemas_that_are_not_installed_are_simply_skipped() {
    let _serial = serial();
    let fx = fixture!(
        "gs-bare",
        Layout {
            other_schemas: false,
            ..PLAIN
        }
    );
    assert!(fx.gnome.others.is_empty());
    assert!(fx.gnome.status().is_some());
}

#[test]
fn without_a_custom_keybindings_list_there_is_no_backend() {
    let _serial = serial();
    let dir = Sandbox::new("gs-nolist", "GNOME");
    let xml = media_xml(false).replace("custom-keybindings", "something-else");
    std::fs::write(
        dir.root.join("t.gschema.xml"),
        format!("<schemalist>{xml}{CUSTOM_XML}</schemalist>"),
    )
    .expect("xml");
    if !std::process::Command::new("glib-compile-schemas")
        .arg(&dir.root)
        .status()
        .is_ok_and(|s| s.success())
    {
        println!("SKIPPED: glib-compile-schemas not installed");
        return;
    }
    let source = gio::SettingsSchemaSource::from_directory(&dir.root, None, false).expect("source");
    assert!(Gnome::open(&source, false, None, fake_parse).is_none());
}

#[test]
fn a_custom_binding_on_the_key_is_a_clash_however_it_is_spelled() {
    let _serial = serial();
    for (case, spelling) in [
        ("control", "<Control><Alt>t"),
        ("primary", "<Primary><Alt>t"),
        ("ctrl-upper", "<Ctrl><Alt>T"),
        ("order", "<Alt><Control>t"),
    ] {
        let fx = fixture!(&format!("gs-clash-{case}"));
        fx.add_custom(OTHER_PATH, "kgx", spelling);
        assert!(fx.gnome.status().is_none(), "{spelling}");
    }
}

#[test]
fn near_misses_are_not_a_clash() {
    let _serial = serial();
    let fx = fixture!("gs-near");
    for binding in [
        "<Shift><Control><Alt>t",
        "<Control>t",
        "<Control><Alt>y",
        "",
        "disabled",
    ] {
        fx.add_custom(OTHER_PATH, "x", binding);
        assert!(fx.gnome.status().is_some(), "{binding:?}");
        fx.gnome.media.reset(LIST_KEY);
    }
}

#[test]
fn a_clash_in_any_schema_family_is_found() {
    let _serial = serial();
    let list_or_text: [(&str, &str, bool); 9] = [
        (MEDIA_KEYS, "screensaver", true),
        (MEDIA_KEYS, "help", false),
        ("org.gnome.shell.keybindings", "one", true),
        ("org.gnome.shell.keybindings", "two", false),
        ("org.gnome.desktop.wm.keybindings", "one", true),
        ("org.gnome.desktop.wm.keybindings", "two", false),
        ("org.gnome.mutter.keybindings", "one", true),
        ("org.gnome.mutter.wayland.keybindings", "one", true),
        ("org.gnome.mutter.wayland.keybindings", "two", false),
    ];
    for (n, (schema, key, is_list)) in list_or_text.into_iter().enumerate() {
        let fx = fixture!(&format!("gs-family-{n}"));
        let settings = fx.settings(schema);
        if is_list {
            settings.set_strv(key, ["<Primary><Alt>T"]).expect("set");
        } else {
            settings.set_string(key, "<Ctrl><Alt>t").expect("set");
        }
        assert!(fx.gnome.status().is_none(), "{schema} {key}");
        settings.reset(key);
        assert!(fx.gnome.status().is_some(), "{schema} {key} after reset");
    }
}

#[test]
fn a_hostile_path_in_the_list_is_skipped_not_opened() {
    let _serial = serial();
    let fx = fixture!("gs-hostile");
    fx.gnome
        .media
        .set_strv(LIST_KEY, ["no-slashes", "//", "/a//b/", ""])
        .expect("list");
    assert!(fx.gnome.status().is_some());
}

#[test]
fn apply_writes_the_slot_and_appends_it_after_the_other_entries() {
    let _serial = serial();
    let fx = fixture!("gs-apply");
    fx.add_custom(OTHER_PATH, "kgx", "<Super>k");
    fx.add_custom(SECOND_PATH, "foo", "<Super>f");
    fx.gnome.apply().expect("apply");
    assert_eq!(fx.list(), [OTHER_PATH, SECOND_PATH, SLOT_PATH]);
    let slot = fx.custom(SLOT_PATH);
    assert_eq!(slot.string("name"), "Terminal");
    assert_eq!(slot.string("command"), "xdg-terminal-exec");
    assert_eq!(slot.string("binding"), "<Control><Alt>t");
    assert_eq!(fx.custom(OTHER_PATH).string("command"), "kgx", "untouched");
    assert_eq!(fx.custom(SECOND_PATH).string("binding"), "<Super>f");
    let status = fx.gnome.status().expect("still available");
    assert!(status.is_tililix, "our slot is ours, not a clash");
}

#[test]
fn our_slot_stays_available_when_another_binding_takes_the_key_later() {
    let _serial = serial();
    let fx = fixture!("gs-late-clash");
    fx.gnome.apply().expect("apply");
    fx.add_custom(OTHER_PATH, "kgx", "<Primary><Alt>t");
    assert!(
        fx.gnome.status().is_some_and(|s| s.is_tililix),
        "Restore must still find our slot"
    );
}

#[test]
fn apply_twice_changes_nothing_the_second_time() {
    let _serial = serial();
    let fx = fixture!("gs-twice");
    fx.gnome.apply().expect("first");
    fx.gnome.apply().expect("second");
    assert_eq!(fx.list(), [SLOT_PATH]);
}

#[test]
fn apply_refuses_a_taken_key_and_a_foreign_slot_and_writes_nothing() {
    let _serial = serial();
    let fx = fixture!("gs-refuse");
    fx.add_custom(OTHER_PATH, "kgx", "<Control><Alt>t");
    assert!(fx.gnome.apply().is_err());
    assert_eq!(fx.list(), [OTHER_PATH]);
    assert!(fx.custom(SLOT_PATH).user_value("command").is_none());

    let fx = fixture!("gs-foreign");
    fx.add_custom(SLOT_PATH, "my-own-thing", "<Super>m");
    assert!(
        fx.gnome.apply().is_err(),
        "a user's slot is never taken over"
    );
    assert_eq!(fx.custom(SLOT_PATH).string("command"), "my-own-thing");
}

#[test]
fn capture_records_the_slot_only_when_it_was_absent() {
    let _serial = serial();
    let fx = fixture!("gs-capture");
    let mut state = State::default();
    fx.gnome.capture(&mut state);
    assert!(state.gnome_shortcut);
    fx.gnome.apply().expect("apply");
    let mut again = State::default();
    fx.gnome.capture(&mut again);
    assert!(!again.gnome_shortcut, "already there: not ours to remove");

    let mut kept = State {
        gnome_shortcut: true,
        ..State::default()
    };
    kept.merge_missing(&again);
    assert!(kept.gnome_shortcut, "the oldest record wins");
}

#[test]
fn rollback_removes_only_our_path_and_resets_the_slot() {
    let _serial = serial();
    let fx = fixture!("gs-rollback");
    fx.add_custom(OTHER_PATH, "kgx", "<Super>k");
    fx.add_custom(SECOND_PATH, "foo", "<Super>f");
    let mut attempt = State::default();
    fx.gnome.capture(&mut attempt);
    fx.gnome.apply().expect("apply");
    fx.gnome.rollback(&attempt).expect("rollback");
    assert_eq!(fx.list(), [OTHER_PATH, SECOND_PATH], "order kept");
    let slot = fx.custom(SLOT_PATH);
    for key in ["name", "command", "binding"] {
        assert!(slot.user_value(key).is_none(), "{key} reset");
    }
    assert_eq!(fx.custom(OTHER_PATH).string("command"), "kgx");
}

#[test]
fn a_state_that_did_not_add_the_slot_removes_nothing() {
    let _serial = serial();
    let fx = fixture!("gs-not-added");
    fx.gnome.apply().expect("apply");
    fx.gnome.rollback(&State::default()).expect("rollback");
    assert_eq!(fx.list(), [SLOT_PATH]);
}

#[test]
fn a_slot_the_user_edited_is_left_alone() {
    let _serial = serial();
    let added = State {
        gnome_shortcut: true,
        ..State::default()
    };
    for (key, value) in [("command", "kgx"), ("binding", "<Super>t")] {
        let fx = fixture!(&format!("gs-edited-{key}"));
        fx.gnome.apply().expect("apply");
        fx.custom(SLOT_PATH).set_string(key, value).expect("edit");
        fx.gnome.rollback(&added).expect("rollback");
        fx.gnome.remove().expect("restore with no state");
        assert_eq!(fx.list(), [SLOT_PATH], "{key} edited: still listed");
        assert_eq!(fx.custom(SLOT_PATH).string(key), value);
    }
}

#[test]
fn restore_with_no_state_removes_a_slot_that_is_still_ours() {
    let _serial = serial();
    let fx = fixture!("gs-restore");
    fx.add_custom(OTHER_PATH, "kgx", "<Super>k");
    fx.gnome.apply().expect("apply");
    fx.gnome.remove().expect("restore");
    assert_eq!(fx.list(), [OTHER_PATH]);
    fx.gnome.remove().expect("nothing left to do");
    assert_eq!(fx.list(), [OTHER_PATH]);
}

#[test]
fn a_half_written_slot_is_cleaned_up_after_a_failed_apply() {
    let _serial = serial();
    let fx = fixture!("gs-partial");
    let slot = fx.custom(SLOT_PATH);
    slot.set_string("name", "Terminal").expect("name");
    slot.set_string("command", COMMAND).expect("command");
    let added = State {
        gnome_shortcut: true,
        ..State::default()
    };
    fx.gnome.rollback(&added).expect("rollback");
    for key in ["name", "command", "binding"] {
        assert!(slot.user_value(key).is_none(), "{key}");
    }
    assert!(fx.list().is_empty());
}

#[test]
fn a_half_written_slot_holding_a_foreign_command_is_not_touched() {
    let _serial = serial();
    let fx = fixture!("gs-partial-foreign");
    let slot = fx.custom(SLOT_PATH);
    slot.set_string("command", "mine").expect("command");
    fx.gnome.remove().expect("remove");
    assert_eq!(slot.string("command"), "mine");
}

#[test]
fn ubuntu_follows_only_with_its_key_on_the_shortcut_and_the_exec_on_xdg() {
    let _serial = serial();
    let ubuntu = Layout {
        terminal_key: true,
        ..PLAIN
    };
    let fx = fixture!("gs-follows", ubuntu);
    assert!(
        !fx.gnome.follows_on_ubuntu(),
        "exec is still gnome-terminal"
    );
    let apps = fx.settings(DEFAULT_APPS);
    apps.set_string("exec", COMMAND).expect("exec");
    assert!(fx.gnome.follows_on_ubuntu());
    fx.settings(MEDIA_KEYS)
        .set_strv("terminal", ["<Super>t"])
        .expect("rebind");
    assert!(!fx.gnome.follows_on_ubuntu(), "the key moved");
    fx.settings(MEDIA_KEYS)
        .set_strv("terminal", ["<Super>t", "<Primary><Alt>t"])
        .expect("two keys");
    assert!(fx.gnome.follows_on_ubuntu(), "one of several is enough");
    apps.set_string("exec", "gnome-terminal").expect("exec");
    assert!(!fx.gnome.follows_on_ubuntu());

    let plain = fixture!("gs-follows-plain");
    plain
        .settings(DEFAULT_APPS)
        .set_string("exec", COMMAND)
        .expect("exec");
    assert!(!plain.gnome.follows_on_ubuntu(), "no terminal key");
}

#[test]
fn the_backend_needs_xdg_gnome_and_the_real_settings() {
    let mut sandbox = Sandbox::new("gs-gate", "ubuntu:GNOME");
    sandbox.env.system_settings = true;
    assert!(gate(&sandbox.env, true));
    assert!(!gate(&sandbox.env, false), "no xdg backend");
    sandbox.env.system_settings = false;
    assert!(!gate(&sandbox.env, true), "tests never reach dconf");
    sandbox.env.system_settings = true;
    for desktop in ["KDE", "X-Cinnamon", "gnome", "GNOME-Classic", ""] {
        sandbox.env.current_desktop = desktop.into();
        assert!(!gate(&sandbox.env, true), "{desktop:?}");
    }
    sandbox.env.current_desktop = "GNOME-Classic:GNOME".into();
    assert!(gate(&sandbox.env, true));
}

/// The real parser, over a display: spellings that differ in text but not in meaning.
#[test]
#[ignore = "needs a display; run via scripts/gtk-test.sh gnome_shortcut_real_parser"]
fn gnome_shortcut_real_parser_normalises_spellings() {
    crate::test_display::init_test_display_without_gl();
    let wanted = parse_accel(BINDING).expect("parses");
    for same in ["<Primary><Alt>t", "<Ctrl><Alt>T", "<Alt><Control>t"] {
        assert_eq!(parse_accel(same), Some(wanted), "{same}");
    }
    for other in [
        "<Control><Shift><Alt>t",
        "<Control>t",
        "<Super><Alt>t",
        "<Control><Alt>y",
    ] {
        assert_ne!(parse_accel(other), Some(wanted), "{other}");
    }
    for nothing in ["", "disabled", "<Control>"] {
        assert_eq!(parse_accel(nothing), None, "{nothing:?}");
    }
}

/// The whole scan with GTK's parser, so a clash spelled `<Primary>` and `<Ctrl>...T` is caught.
#[test]
#[ignore = "needs a display; run via scripts/gtk-test.sh gnome_shortcut_real_parser"]
fn gnome_shortcut_real_parser_finds_clashes_in_every_spelling() {
    crate::test_display::init_test_display_without_gl();
    let _serial = serial();
    let Some(mut fx) = fixture("gs-real-parser", PLAIN) else {
        return;
    };
    fx.gnome.parse = parse_accel;
    assert!(fx.gnome.status().is_some());
    fx.add_custom(OTHER_PATH, "kgx", "<Ctrl><Alt>T");
    assert!(fx.gnome.status().is_none());
    fx.gnome.media.reset(LIST_KEY);
    fx.settings("org.gnome.mutter.keybindings")
        .set_strv("one", ["<Primary><Alt>t"])
        .expect("set");
    assert!(fx.gnome.status().is_none());
}

type Writable = fn(&gio::Settings, &str) -> bool;

#[test]
fn a_locked_down_dconf_makes_the_backend_unavailable() {
    let _serial = serial();
    let locks: [(&str, Writable); 4] = [
        ("list", |_, key| key != LIST_KEY),
        ("name", |_, key| key != "name"),
        ("command", |_, key| key != "command"),
        ("binding", |_, key| key != "binding"),
    ];
    for (what, writable) in locks {
        let mut fx = fixture!(&format!("gs-locked-{what}"));
        assert!(fx.gnome.status().is_some(), "{what}: free before the lock");
        fx.gnome.writable = writable;
        assert!(fx.gnome.status().is_none(), "{what} locked");
        assert!(fx.gnome.apply().is_err(), "{what} locked");
        assert!(fx.list().is_empty(), "{what}: nothing written");
    }
}

#[test]
fn restore_removes_our_slot_even_when_another_program_took_the_key() {
    let _serial = serial();
    let added = State {
        gnome_shortcut: true,
        ..State::default()
    };
    for with_state in [true, false] {
        let fx = fixture!(&format!("gs-restore-unprobed-{with_state}"));
        fx.gnome.apply().expect("apply");
        fx.add_custom(OTHER_PATH, "kgx", "<Primary><Alt>t");
        if with_state {
            fx.gnome.rollback(&added).expect("with state");
        } else {
            fx.gnome.remove().expect("without state");
        }
        assert_eq!(fx.list(), [OTHER_PATH], "state {with_state}");
        assert!(fx.custom(SLOT_PATH).user_value("command").is_none());
    }
}
