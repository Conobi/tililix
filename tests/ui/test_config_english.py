"""Profile names written to config.toml never follow the UI language.

The binary is copied into a temp prefix so that its exe-relative catalogue
directory (the first candidate tililix-i18n searches) holds a trap French
catalogue: it translates only words that are config values. A regression
that marks one of them writes the French word into config.toml.
"""

import shutil
import subprocess
import tomllib

import pytest

from helpers.app import TililixApp
from helpers.atspi import AtSpiHelper
from test_profiles import _saved_profiles, _showing_button

TRAPS = {
    "Profile": "Profil-PIEGE",
    "Profile 2": "Profil 2-PIEGE",
    " (copy)": " (copie-PIEGE)",
    "{source} (copy)": "{source} (copie-PIEGE)",
    "default": "defaut-PIEGE",
    "Default": "Defaut-PIEGE",
}

CONFIG = """\
default_profile = "default"

[profiles.default]
color_scheme = "aci"
"""


def _non_c_locale():
    """A generated UTF-8 locale other than C/POSIX, French first, or None."""
    out = subprocess.run(["locale", "-a"], capture_output=True, text=True, check=True).stdout
    names = [
        n
        for n in out.split()
        if n.lower().endswith((".utf8", ".utf-8")) and not n.startswith(("C.", "POSIX"))
    ]
    return next((n for n in names if n.startswith("fr_")), names[0] if names else None)


def _trap_catalogue(locale_dir):
    """Compiles TRAPS into <locale_dir>/fr/LC_MESSAGES/tililix.mo."""
    locale_dir.mkdir(parents=True)
    po = locale_dir / "trap.po"
    lines = ['msgid ""', 'msgstr ""', '"Content-Type: text/plain; charset=UTF-8\\n"', '"Language: fr\\n"', ""]
    for msgid, msgstr in TRAPS.items():
        lines += [f'msgid "{msgid}"', f'msgstr "{msgstr}"', ""]
    po.write_text("\n".join(lines), encoding="utf-8")
    mo = locale_dir / "fr" / "LC_MESSAGES" / "tililix.mo"
    mo.parent.mkdir(parents=True)
    subprocess.run(["msgfmt", "-o", str(mo), str(po)], check=True)


@pytest.fixture(autouse=True)
def reset_state():
    """No-op override: this test owns its app instance."""
    yield


@pytest.fixture
def french_app(tmp_path):
    """A Tililix under LANGUAGE=fr whose catalogue only translates config values."""
    locale = _non_c_locale()
    if shutil.which("msgfmt") is None or locale is None:
        pytest.fail("needs msgfmt and a generated non-C UTF-8 locale (see locale -a)")
    prefix = tmp_path / "prefix"
    (prefix / "bin").mkdir(parents=True)
    binary = prefix / "bin" / "tililix"
    shutil.copy2(TililixApp().binary, binary)
    _trap_catalogue(prefix / "share" / "locale")
    config_dir = tmp_path / "xdg" / "tililix"
    config_dir.mkdir(parents=True)
    (config_dir / "config.toml").write_text(CONFIG)
    app = TililixApp(binary=str(binary))
    app.extra_env = {
        "XDG_CONFIG_HOME": str(tmp_path / "xdg"),
        "LC_ALL": locale,
        "LANGUAGE": "fr",
    }
    app.start()
    atspi = AtSpiHelper(app_name="tililix", pid=app.process.pid)
    atspi.wait_for(lambda: atspi.find_app() is not None, timeout=10.0, msg="app in AT-SPI")
    yield app, atspi, config_dir / "config.toml"
    if app.is_running:
        app.stop()


def _editor_button(atspi, name, profile):
    """The SHOWING button `name` on the editor page of `profile`, or None.

    Adding or cloning a profile replaces the preferences dialog, and the
    closing one's editor can stay SHOWING for a while: only a button under
    the navigation page titled after `profile` belongs to the new editor.
    """
    for b in atspi.find_all_by_role("push_button"):
        if (b.get_name() or "") != name or not atspi.is_showing(b):
            continue
        node = b.get_parent()
        while node is not None:
            if (node.get_name() or "") == profile:
                return b
            node = node.get_parent()
    return None


def _click_when_showing(atspi, find, msg):
    """Waits until `find()` returns a node, then acts on that same node.

    A second lookup after the wait could miss a node that was there a
    moment before, as dialogs get replaced.
    """
    found = []

    def present():
        found[:] = [find()]
        return found[0] is not None

    atspi.wait_for(present, msg=msg)
    atspi.do_action(found[0])


def test_new_and_cloned_profile_names_stay_english(french_app):
    """config-values-stay-english: an added and a cloned profile keep their English names."""
    app, atspi, config_path = french_app
    app.activate_action("app.preferences")
    _click_when_showing(atspi, lambda: _showing_button(atspi, "Add Profile"),
                        "the preferences' profile list")
    _click_when_showing(atspi, lambda: _editor_button(atspi, "Apply", "Profile"),
                        "the new profile's editor")
    atspi.wait_for(lambda: "Profile" in _saved_profiles(config_path), timeout=3.0,
                   msg="the new profile saved under its English name")
    _click_when_showing(atspi, lambda: _editor_button(atspi, "Clone Profile", "Profile"),
                        "the saved profile's editor")
    _click_when_showing(atspi, lambda: _editor_button(atspi, "Apply", "Profile (copy)"),
                        "the clone's editor")
    atspi.wait_for(lambda: "Profile (copy)" in _saved_profiles(config_path), timeout=3.0,
                   msg="the clone saved under its English name")
    with open(config_path, "rb") as f:
        saved = tomllib.load(f)
    assert saved["default_profile"] == "default"
    assert set(saved["profiles"]) == {"default", "Profile", "Profile (copy)"}
    assert "PIEGE" not in config_path.read_text()
