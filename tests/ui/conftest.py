"""Session-scoped pytest fixtures for Tililix UI tests."""

import pytest

from helpers.app import TililixApp
from helpers.atspi import AtSpiHelper
from helpers.actions import KEYBINDS


@pytest.hookimpl(hookwrapper=True)
def pytest_runtest_makereport(item, call):
    """On a failure, attach the stderr tail of every instance started so far."""
    outcome = yield
    report = outcome.get_result()
    if report.failed:
        for instance in TililixApp.started:
            tail = instance.log_tail()
            if tail:
                report.sections.append((f"tililix stderr ({instance.app_id})", tail))


@pytest.fixture(scope="session")
def app():
    """Launch Tililix once for the entire test session."""
    application = TililixApp()
    # The debug workspace dump lets scenarios read model state that the
    # accessibility tree cannot show (a maximized session's hidden panes).
    application.extra_env = {"TILILIX_DEBUG": "1"}
    application.start()
    yield application
    application.stop()


@pytest.fixture(scope="session")
def atspi(app):
    """AT-SPI helper bound to the running Tililix instance."""
    helper = AtSpiHelper(app_name="tililix")
    # The app registers on the a11y bus a moment after its D-Bus name
    # appears, so poll instead of looking once.
    helper.wait_for(
        lambda: helper.find_app() is not None,
        timeout=5.0,
        msg="Tililix in the AT-SPI tree",
    )
    return helper


@pytest.fixture(autouse=True)
def reset_state(app, atspi):
    """Reset to single-pane, single-tab state between tests."""
    yield
    # Close extra panes until only one remains.
    for _ in range(10):
        try:
            atspi._app = None
            groups = atspi.find_all_by_role("grouping")
            terminals = [g for g in groups if "Terminal pane" in (g.get_name() or "")]
            if len(terminals) <= 1:
                break
            count_before = len(terminals)
            app.send_keys(KEYBINDS["terminal.close"])
            atspi.wait_for(
                lambda: len([
                    g for g in atspi.find_all_by_role("grouping")
                    if "Terminal pane" in (g.get_name() or "")
                ]) < count_before,
                timeout=2.0,
                msg="pane count to decrease after close",
            )
        except Exception:
            break

    # Close extra tabs until only one remains.
    for _ in range(10):
        try:
            atspi._app = None
            tabs = atspi.find_all_by_role("page_tab")
            if len(tabs) <= 1:
                break
            count_before = len(tabs)
            app.activate_action("win.close-session")
            atspi.wait_for(
                lambda: atspi.count_by_role("page_tab") < count_before,
                timeout=2.0,
                msg="tab count to decrease after close",
            )
        except Exception:
            break
