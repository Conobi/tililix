"""Tests that kill the app — run last via separate fixture."""

import time

import pytest

from helpers.actions import KEYBINDS


@pytest.fixture
def fresh_app(tmp_path):
    """A separate Tililix with default settings, ready for keys once its pane has the focus."""
    from helpers.app import TililixApp, default_config_home
    from helpers.atspi import AtSpiHelper

    application = TililixApp()
    application.extra_env = {"XDG_CONFIG_HOME": default_config_home(tmp_path)}
    application.start()
    atspi = AtSpiHelper(app_name="tililix", pid=application.process.pid)
    atspi.wait_for(
        lambda: atspi.focused_terminal_pane() is not None,
        timeout=5.0,
        msg="the fresh instance's pane focused",
    )
    yield application
    if application.is_running:
        application.stop()


def test_close_last_tab_quits(fresh_app):
    """Closing the only tab quits the application."""
    assert fresh_app.is_running
    fresh_app.send_keys(KEYBINDS["terminal.close"])
    deadline = time.monotonic() + 5.0
    while time.monotonic() < deadline:
        if not fresh_app.is_running:
            return
        time.sleep(0.2)
    pytest.fail("App did not quit after closing the last pane")
