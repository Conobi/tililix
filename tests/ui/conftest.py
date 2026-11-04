"""Session-scoped pytest fixtures for Tililix UI tests."""

import json

import pytest

from helpers.app import REFUSAL, TililixApp, default_config_home, require_test_display
from helpers.atspi import AtSpiHelper


def pytest_configure(config):
    """Stop the whole run, before collection, unless scripts/ui-test.sh set up a private display."""
    try:
        require_test_display()
    except RuntimeError:
        raise pytest.UsageError(REFUSAL) from None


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
def app(tmp_path_factory):
    """Launch Tililix once for the entire test session.

    A private XDG_CONFIG_HOME with default settings keeps the developer's config (key
    bindings, profiles) out of the scenarios.
    """
    application = TililixApp()
    # The debug workspace dump lets scenarios read model state that the
    # accessibility tree cannot show (a maximized tab's hidden panes).
    application.extra_env = {
        "XDG_CONFIG_HOME": default_config_home(tmp_path_factory.mktemp("xdg-config")),
        "TILILIX_DEBUG": "1",
    }
    application.start()
    yield application
    application.stop()


@pytest.fixture(scope="session")
def atspi(app):
    """AT-SPI helper bound to the running Tililix instance.

    Bound by process id: other tests start instances of their own beside it.
    """
    helper = AtSpiHelper(app_name="tililix", pid=app.process.pid)
    # The app registers on the a11y bus a moment after its D-Bus name
    # appears, so poll instead of looking once.
    helper.wait_for(
        lambda: helper.find_app() is not None,
        timeout=5.0,
        msg="Tililix in the AT-SPI tree",
    )
    return helper


def _listed(app):
    """`list --json` of the instance, parsed."""
    result = app.cli("list", "--json")
    assert result.returncode == 0, result.stderr
    return json.loads(result.stdout)


def _reset_workspace(app, atspi):
    """Leave one window holding one fresh tab with one pane, and return that pane.

    A new tab is opened and every other tab and window closed through the
    CLI, so nothing a test did survives: extra panes, a maximized pane
    (whose siblings are absent from the accessibility tree), tab and pane
    context colours, custom titles, popovers anchored in the old tab.
    None of it depends on the keyboard focus, which a test may have lost.
    """
    listed = _listed(app)
    keeper = listed["windows"][0]["tabs"][0]["panes"][0]["pane"]
    created = app.cli("tab", "--pane", str(keeper))
    assert created.returncode == 0, created.stderr
    fresh = int(created.stdout)
    for window in listed["windows"][1:]:
        app.cli("close", "window", "--pane", str(window["tabs"][0]["panes"][0]["pane"]))
    for tab in listed["windows"][0]["tabs"]:
        app.cli("close", "tab", "--pane", str(tab["panes"][0]["pane"]))

    def reset():
        windows = _listed(app)["windows"]
        return (
            len(windows) == 1
            and len(windows[0]["tabs"]) == 1
            and [(p["pane"], p["maximized"]) for p in windows[0]["tabs"][0]["panes"]]
            == [(fresh, False)]
        )

    atspi.wait_for(reset, timeout=5.0, msg="one window, one tab, one pane")
    return fresh


@pytest.fixture(autouse=True)
def reset_state(app, atspi):
    """Start every test from one focused pane in one tab of one window.

    Runs before the test rather than after it, so neither a failed test
    nor another instance closing (which drops the X keyboard focus on a
    display without a window manager) leaks into the next one. The reset
    is verified on the model, then on what the window shows.
    """
    _reset_workspace(app, atspi)
    app.focus_window()

    def ready():
        panes = atspi.terminal_panes()
        return len(panes) == 1 and atspi.is_focused(panes[0]) and atspi.page_tabs() == []

    atspi.wait_for(ready, timeout=5.0, msg="the lone pane focused, no tab bar")
    yield
