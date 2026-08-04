"""Session-scoped pytest fixtures for Tililix UI tests."""

import pytest

from helpers.app import TililixApp
from helpers.atspi import AtSpiHelper
from helpers.actions import KEYBINDS


@pytest.fixture(scope="session")
def app():
    """Launch Tililix once for the entire test session."""
    application = TililixApp()
    application.start()
    yield application
    application.stop()


@pytest.fixture(scope="session")
def atspi():
    """AT-SPI helper bound to the running Tililix instance."""
    return AtSpiHelper(app_name="tililix")


@pytest.fixture(autouse=True)
def reset_state(app, atspi):
    """Reset to single-pane, single-tab state between tests."""
    yield
    for _ in range(10):
        try:
            groups = atspi.find_all_by_role("grouping")
            terminals = [g for g in groups if "Terminal pane" in (g.get_name() or "")]
            if len(terminals) <= 1:
                break
            app.send_keys(KEYBINDS["terminal.close"])
        except Exception:
            break

    for _ in range(10):
        try:
            atspi._app = None
            tabs = atspi.find_all_by_role("page_tab")
            if len(tabs) <= 1:
                break
            app.activate_action("win.close-session")
        except Exception:
            break
