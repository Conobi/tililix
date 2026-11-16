"""Ctrl+Tab in recently used order: a tap, a held chord, and the setting off.

Runs its own Tililix instance per scenario (the setting is read from the
config file at start) with TILILIX_DEBUG set, so the workspace dump shows
which tab is active.
"""

import subprocess
import time

import pytest

from helpers.app import TililixApp
from helpers.atspi import AtSpiHelper


@pytest.fixture(autouse=True)
def reset_state():
    """No-op override: these tests own their app instance."""
    yield


def _start(tmp_path, behavior):
    """A Tililix under a private config holding `behavior` (a TOML body)."""
    config_dir = tmp_path / "tililix"
    config_dir.mkdir()
    (config_dir / "config.toml").write_text(behavior)
    app = TililixApp()
    app.extra_env = {"XDG_CONFIG_HOME": str(tmp_path), "TILILIX_DEBUG": "1"}
    app.start()
    atspi = AtSpiHelper(app_name="tililix", pid=app.process.pid)
    atspi.wait_for(lambda: atspi.find_app() is not None, timeout=10.0, msg="app in AT-SPI")
    return app, atspi


def _active_index(app):
    """Position of the active tab in the first window's tab bar order."""
    window = app.dump_workspace()["windows"][0]
    return window["tabs"].index(window["active"])


def _open_three_tabs(app, atspi):
    """Opens two more tabs; the newest is active and the window has the focus."""
    for _ in range(2):
        app.activate_action("win.new-tab")
    atspi.wait_for(lambda: len(app.dump_workspace()["windows"][0]["tabs"]) == 3,
                   msg="three tabs")
    atspi.wait_for(lambda: _active_index(app) == 2, msg="the newest tab active")
    app.focus_window()
    atspi.wait_for(lambda: atspi.focused_terminal_pane() is not None,
                   timeout=10.0, msg="a focused terminal")


@pytest.fixture
def recent_app(tmp_path):
    """Default settings (recently used order on): three tabs, the last active."""
    app, atspi = _start(tmp_path, "")
    _open_three_tabs(app, atspi)
    yield app, atspi
    if app.is_running:
        app.stop()


@pytest.fixture
def bar_order_app(tmp_path):
    """The switch off: three tabs, the last active."""
    app, atspi = _start(tmp_path, "[behavior]\ncycle_tabs_by_recent_use = false\n")
    _open_three_tabs(app, atspi)
    yield app, atspi
    if app.is_running:
        app.stop()


def _hold_ctrl(keys, release=True):
    """Ctrl down, each of `keys` pressed in turn, then Ctrl up (XTEST path)."""
    argv = ["xdotool", "keydown", "ctrl"]
    for key in keys:
        argv += ["sleep", "0.15", "key", key]
    if release:
        argv += ["sleep", "0.15", "keyup", "ctrl"]
    subprocess.run(argv, check=True, timeout=10)


def _hold_ctrl_and_press_tab(times):
    """Ctrl down, Tab `times` times, Ctrl up: one held chord."""
    _hold_ctrl(["Tab"] * times)


def test_ctrl_tab_tap_flips_back_and_a_held_chord_walks_the_history(recent_app):
    app, atspi = recent_app
    # History, most recent first: tab 2, tab 1, tab 0.
    app.send_keys("ctrl+Tab")
    atspi.wait_for(lambda: _active_index(app) == 1, msg="tap: the tab used before")
    # History: 1, 2, 0. Two steps with Ctrl held reach the third most recent.
    _hold_ctrl_and_press_tab(2)
    atspi.wait_for(lambda: _active_index(app) == 0, msg="held: the third most recent")
    # The release committed it: History is now 0, 1, 2, so a tap goes to 1.
    app.send_keys("ctrl+Tab")
    atspi.wait_for(lambda: _active_index(app) == 1, msg="the held chord was committed")


def test_the_tab_changes_only_on_release(recent_app):
    app, atspi = recent_app
    # History: 2, 1, 0. Ctrl is still down after the two steps.
    _hold_ctrl(["Tab", "Tab"], release=False)
    try:
        time.sleep(0.5)
        assert _active_index(app) == 2, "the active tab holds while Ctrl is down"
    finally:
        subprocess.run(["xdotool", "keyup", "ctrl"], check=True, timeout=10)
    atspi.wait_for(lambda: _active_index(app) == 0, msg="the release commits the candidate")


def test_down_then_enter_picks_a_row_of_the_switcher(recent_app):
    app, atspi = recent_app
    # History 2, 1, 0: Tab lands on tab 1, Down on tab 0, Enter commits it
    # while Ctrl is still held.
    _hold_ctrl(["Tab", "Down", "Return"], release=False)
    try:
        atspi.wait_for(lambda: _active_index(app) == 0, msg="Enter committed the row")
    finally:
        subprocess.run(["xdotool", "keyup", "ctrl"], check=True, timeout=10)


def test_escape_cancels_a_held_cycle(recent_app):
    app, atspi = recent_app
    _hold_ctrl(["Tab", "Tab", "Escape"])
    time.sleep(0.5)
    assert _active_index(app) == 2, "Escape cancelled: nothing changed"


def test_shift_tab_steps_a_held_cycle_back(recent_app):
    app, atspi = recent_app
    # History 2, 1, 0: Tab, Tab, Tab, Shift+Tab leaves the candidate on tab 0.
    _hold_ctrl(["Tab", "Tab", "Tab", "shift+Tab"])
    atspi.wait_for(lambda: _active_index(app) == 0, msg="stepped back to the third most recent")


def test_with_the_setting_off_ctrl_tab_follows_the_tab_bar(bar_order_app):
    app, atspi = bar_order_app
    app.send_keys("ctrl+Tab")
    atspi.wait_for(lambda: _active_index(app) == 0, msg="last tab + Ctrl+Tab wraps")
    app.send_keys("ctrl+Tab")
    atspi.wait_for(lambda: _active_index(app) == 1, msg="then the next one right")
    app.send_keys("ctrl+Next")
    atspi.wait_for(lambda: _active_index(app) == 2, msg="Ctrl+PageDown stays bar order")


@pytest.fixture
def unbound_page_down_app(tmp_path):
    """Ctrl+PageDown unbound by the user: three tabs, the last active."""
    app, atspi = _start(tmp_path, '[keybindings]\n"ctrl+page_down" = ""\n')
    _open_three_tabs(app, atspi)
    yield app, atspi
    if app.is_running:
        app.stop()


def test_ctrl_shift_tab_goes_left_and_wraps_from_the_first_to_the_last(recent_app):
    app, atspi = recent_app
    app.send_keys("ctrl+shift+Tab")
    atspi.wait_for(lambda: _active_index(app) == 1, msg="one tab left")
    app.send_keys("ctrl+shift+Tab")
    atspi.wait_for(lambda: _active_index(app) == 0, msg="the first tab")
    app.send_keys("ctrl+shift+Tab")
    atspi.wait_for(lambda: _active_index(app) == 2, msg="wrapped to the last tab")


def test_a_user_can_unbind_a_key_the_tab_view_used_to_handle(unbound_page_down_app):
    app, atspi = unbound_page_down_app
    app.send_keys("ctrl+Next")
    time.sleep(0.5)
    assert _active_index(app) == 2, "an unbound Ctrl+PageDown must not switch tabs"
    app.send_keys("ctrl+Prior")
    atspi.wait_for(lambda: _active_index(app) == 1, msg="Ctrl+PageUp is still bound")
