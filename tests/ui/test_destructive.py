"""Tests that kill the app — run last via separate fixture."""

import time

import pytest

from helpers.actions import KEYBINDS


@pytest.fixture
def fresh_app():
    """Launch a separate Tililix instance for destructive tests."""
    from helpers.app import TililixApp

    application = TililixApp()
    application.start()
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
