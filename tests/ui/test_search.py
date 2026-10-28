"""The find card: Ctrl+Shift+F, the counter, navigation, Escape, the menu item.

Runs its own Tililix. Its XDG_CONFIG_HOME is TILILIX_UI_CONFIG_HOME when set (a
copy of the user's config, for the real-setup check before hand-over), else a
private one with default settings, so the default bindings are what the scenarios see.
"""

import os
import time

import gi
import pytest

gi.require_version("Atspi", "2.0")
from gi.repository import Atspi  # noqa: E402

from helpers.app import TililixApp, default_config_home
from helpers.atspi import AtSpiHelper

ENTRY = "Find in terminal"
# The command line never contains the word it prints, so only output matches.
PRINT_50 = "for i in $(seq 50); do echo nee''dle; done"


@pytest.fixture(scope="module")
def app(tmp_path_factory):
    """A Tililix under its own XDG_CONFIG_HOME."""
    application = TililixApp()
    config_home = os.environ.get("TILILIX_UI_CONFIG_HOME") or default_config_home(
        tmp_path_factory.mktemp("xdg-config"))
    application.extra_env = {"XDG_CONFIG_HOME": config_home, "TILILIX_DEBUG": "1"}
    application.start()
    yield application
    application.stop()


@pytest.fixture(scope="module")
def atspi(app):
    """AT-SPI helper bound to this module's instance."""
    helper = AtSpiHelper(app_name="tililix", pid=app.process.pid)
    helper.wait_for(lambda: helper.find_app() is not None, timeout=10.0, msg="app in AT-SPI")
    return helper


def _entry(atspi):
    """The card's entry, if the card shows."""
    atspi._app = None
    node = atspi.find_by_name(ENTRY)
    return node if node is not None and atspi.is_showing(node) else None


def _counter(atspi):
    """The counter's accessible description ("3 of 50 matches"), or ''."""
    atspi._app = None
    for label in atspi.find_all_by_role("label"):
        description = label.get_description() or ""
        if description.endswith("matches") or description == "No matches":
            return description
    return ""


def _focus_terminal(atspi):
    atspi.wait_for(lambda: atspi.focused_terminal_pane() is not None, timeout=3.0,
                   msg="a focused terminal")


def _open(app, atspi):
    _focus_terminal(atspi)
    app.send_keys("ctrl+shift+f")
    atspi.wait_for(lambda: _entry(atspi) is not None, timeout=3.0, msg="the find card")


@pytest.fixture(autouse=True)
def closed_card(app, atspi):
    """Every scenario ends with the card closed and the terminal focused."""
    yield
    if _entry(atspi) is not None:
        atspi.click_node(_entry(atspi))
        app.send_keys("Escape")
    atspi.wait_for(lambda: _entry(atspi) is None, timeout=3.0, msg="the card closed")


def test_ctrl_shift_f_opens_find_card(app, atspi):
    """Ctrl+Shift+F opens the card with the keys in its entry."""
    _open(app, atspi)
    entry = _entry(atspi)
    atspi.wait_for(lambda: atspi.is_focused(entry) or atspi.focused_terminal_pane() is None,
                   timeout=3.0, msg="the keys left the terminal")


def test_typing_updates_counter(app, atspi):
    """Every keystroke updates the counter: the newest match is selected."""
    _focus_terminal(atspi)
    app.run_shell_line(PRINT_50)
    time.sleep(0.5)
    _open(app, atspi)
    app.type_text("needle")
    atspi.wait_for(lambda: _counter(atspi) == "1 of 50 matches", timeout=5.0,
                   msg="1 of 50")


def test_return_and_shift_return_navigate(app, atspi):
    """Return goes to the next (older) match, Shift+Return back."""
    # Each scenario starts on a fresh pane (reset_state): print the matches again.
    _focus_terminal(atspi)
    app.run_shell_line(PRINT_50)
    time.sleep(0.5)
    _open(app, atspi)
    app.type_text("needle")
    atspi.wait_for(lambda: _counter(atspi).startswith("1 of "), timeout=5.0, msg="a first match")
    app.send_keys("Return")
    atspi.wait_for(lambda: _counter(atspi).startswith("2 of "), timeout=3.0, msg="the next match")
    app.send_keys("shift+Return")
    atspi.wait_for(lambda: _counter(atspi).startswith("1 of "), timeout=3.0, msg="back")


def test_escape_returns_focus_to_terminal(app, atspi):
    """Escape in the card closes it and the terminal gets the keys back."""
    _open(app, atspi)
    app.send_keys("Escape")
    atspi.wait_for(lambda: _entry(atspi) is None, timeout=3.0, msg="the card closed")
    _focus_terminal(atspi)


def test_context_menu_find_opens_card(app, atspi):
    """Right-click on the terminal, "Find…": the card opens."""
    _focus_terminal(atspi)
    atspi.click_node(atspi.showing_terminal_panes()[0], button=3)
    item = []

    def find_item():
        atspi._app = None
        item[:] = [i for i in atspi.find_all_by_role("menu_item") if i.get_name() == "Find…"]
        return bool(item)

    atspi.wait_for(find_item, timeout=3.0, msg='the "Find…" item')
    atspi.click_node(item[0])
    atspi.wait_for(lambda: _entry(atspi) is not None, timeout=3.0, msg="the find card")


def test_no_match_shows_error_state(app, atspi):
    """Nothing found: "No matches" and the entry is flagged invalid once settled."""
    _open(app, atspi)
    app.type_text("zzqxj")

    def flagged():
        entry = _entry(atspi)
        if entry is None:
            return False
        entry.clear_cache()
        return entry.get_state_set().contains(Atspi.StateType.INVALID_ENTRY)

    atspi.wait_for(lambda: _counter(atspi) == "No matches", timeout=5.0, msg="no matches")
    atspi.wait_for(flagged, timeout=3.0, msg="the entry flagged invalid")
