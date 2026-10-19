"""A French session: the GUI is translated, D-Bus replies and the CLI stay English.

scripts/ui-test.sh pins the suite to LC_ALL=C.UTF-8; this module's own
instance drops LC_ALL and runs under a generated non-C locale with
LANGUAGE=fr. It finds the French catalogue in the build's dev dir
($OUT_DIR/locale), as `cargo run` does: nothing is installed.
"""

import gettext
import json
import re
import subprocess
from pathlib import Path

import pytest

from helpers.app import TililixApp
from helpers.atspi import AtSpiHelper

import gi
gi.require_version("Gio", "2.0")
from gi.repository import Gio, GLib

ROOT = Path(__file__).resolve().parents[2]
CLI_INTERFACE = "bi.cono.tililix.Tililix.Cli1"


def _generated_locale():
    """A generated UTF-8 locale other than C/POSIX, as `locale -a` spells it."""
    names = subprocess.run(
        ["locale", "-a"], capture_output=True, text=True, check=True
    ).stdout.split()
    for name in ["en_US.utf8", "fr_FR.utf8"] + names:
        if name in names and name.endswith(".utf8") and not name.startswith(("C.", "POSIX")):
            return name
    pytest.fail("no generated non-C UTF-8 locale in `locale -a`; generate one with locale-gen")


@pytest.fixture(scope="module")
def french(tmp_path_factory):
    """po/fr.po compiled here and read with Python's gettext: the expected msgstrs."""
    localedir = tmp_path_factory.mktemp("locale")
    mo = localedir / "fr" / "LC_MESSAGES" / "tililix.mo"
    mo.parent.mkdir(parents=True)
    subprocess.run(["msgfmt", "-c", "-o", str(mo), str(ROOT / "po" / "fr.po")], check=True)
    return gettext.translation("tililix", localedir=str(localedir), languages=["fr"])


@pytest.fixture(scope="module")
def french_env():
    """The session locale of a French user, minus the wrapper's LC_ALL pin."""
    return {"LC_ALL": None, "LANG": _generated_locale(), "LANGUAGE": "fr"}


@pytest.fixture(scope="module")
def french_app(tmp_path_factory, french_env):
    """A Tililix of its own under the French session locale."""
    application = TililixApp()
    application.extra_env = {
        "XDG_CONFIG_HOME": str(tmp_path_factory.mktemp("xdg-config")),
        **french_env,
    }
    application.start()
    yield application
    application.stop()


@pytest.fixture(scope="module")
def french_atspi(french_app):
    """AT-SPI helper bound to the French instance."""
    helper = AtSpiHelper(app_name="tililix", pid=french_app.process.pid)
    helper.wait_for(lambda: helper.find_app() is not None, timeout=10.0, msg="app in AT-SPI")
    return helper


def _texts(atspi, role):
    """(name, description) of every node with `role`."""
    atspi._app = None
    return [(n.get_name() or "", n.get_description() or "") for n in atspi.find_all_by_role(role)]


def test_the_header_follows_the_session_language(french_atspi, french):
    """gui-follows-session-language: New Tab's name and the Main Menu tooltip are French."""
    new_tab = french.pgettext("header-bar", "New Tab")
    main_menu = french.gettext("Main Menu")
    assert (new_tab, main_menu) != ("New Tab", "Main Menu"), "po/fr.po lacks the header strings"

    def translated():
        texts = _texts(french_atspi, "push_button")
        return any(name == new_tab for name, _ in texts) and any(
            main_menu in pair for pair in texts
        )

    french_atspi.wait_for(translated, timeout=5.0, msg=f"{new_tab!r} and {main_menu!r} buttons")
    english = [pair for pair in _texts(french_atspi, "push_button") if {"New Tab", "Main Menu"} & set(pair)]
    assert english == [], english


def test_the_main_menu_follows_the_session_language(french_app, french_atspi, french):
    """The main menu's rows carry the French labels.

    The menu button's inner toggle button carries the action; the outer
    button exposes none.
    """
    main_menu = french.gettext("Main Menu")
    toggle = next(
        n for n in french_atspi.find_all_by_role("toggle_button")
        if main_menu in (n.get_name(), n.get_description())
    )
    french_app.focus_window()
    french_atspi.do_action(toggle)
    expected = {
        french.pgettext("main-menu", msgid)
        for msgid in ["New Tab", "New Window", "Preferences", "Keyboard Shortcuts", "About Tililix"]
    }
    try:
        french_atspi.wait_for(
            lambda: expected <= {name for name, _ in _texts(french_atspi, "menu_item")},
            timeout=5.0,
            msg=f"menu rows {sorted(expected)}",
        )
    finally:
        french_app.send_keys("Escape")


def test_dbus_replies_stay_english(french_app):
    """dbus-replies-stay-english: a French instance refuses a bad request in English."""
    bus = Gio.bus_get_sync(Gio.BusType.SESSION, None)
    path = "/" + french_app.app_id.replace(".", "/").replace("-", "_")
    with pytest.raises(GLib.Error) as refused:
        bus.call_sync(
            french_app.app_id, path, CLI_INTERFACE, "Split",
            GLib.Variant("(usa{sv})", (0, "sideways", {})),
            None, Gio.DBusCallFlags.NONE, 5000, None,
        )
    assert "unknown split direction 'sideways'" in refused.value.message


def test_a_french_cli_gets_english_errors_from_a_french_instance(french_app, french_env):
    """The CLI process and the instance's reply both stay English."""
    listed = french_app.cli("list", "--json", env_extra=french_env)
    assert listed.returncode == 0, listed.stderr
    result = french_app.cli("maximize", "--pane", "999999", env_extra=french_env)
    assert result.returncode == 1
    assert result.stderr == "error: no pane 999999\n"


def test_list_reports_english_default_titles(french_app, french_atspi, french_env, french):
    """dbus-replies-stay-english: `list --json` gives an untitled tab "Tab <n>", never the French title.

    A command's tab starts titled after the command, so it clears its own
    title (an empty OSC 2) to fall back to the default one.
    """
    onglet = french.gettext("Tab {n}")
    assert onglet != "Tab {n}", "po/fr.po lacks Tab {n}"
    script = r"printf '\033]2;\007'; exec sleep 30"
    opened = french_app.cli(
        "tab", "--pane", "focused", "-e", "sh", "-c", script, env_extra=french_env
    )
    assert opened.returncode == 0, opened.stderr

    def titles():
        listed = french_app.cli("list", "--json", env_extra=french_env)
        assert listed.returncode == 0, listed.stderr
        return [t["title"] for w in json.loads(listed.stdout)["windows"] for t in w["tabs"]]

    french_prefix = onglet.split("{n}")[0]
    default = re.compile(r"(Tab |" + re.escape(french_prefix) + r")\d+")
    french_atspi.wait_for(
        lambda: any(default.fullmatch(t) for t in titles()),
        timeout=5.0,
        msg="an untitled tab listed with a default title",
    )
    listed = titles()
    assert any(re.fullmatch(r"Tab \d+", t) for t in listed), listed
    assert not any(t.startswith(french_prefix) for t in listed), listed
