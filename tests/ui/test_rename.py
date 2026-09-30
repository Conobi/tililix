"""Renaming a tab: `tililix rename`, and the rename popover (F2, menu, double-click).

Runs its own Tililix under a private, empty XDG_CONFIG_HOME, like test_cli, so
the default F2 binding and the default titles are what the scenarios see.
"""

import json
import os
import subprocess
import time

import pytest

from helpers.app import TililixApp
from helpers.atspi import AtSpiHelper


@pytest.fixture(scope="module")
def app(tmp_path_factory):
    """A Tililix with default settings under a temporary XDG_CONFIG_HOME."""
    application = TililixApp()
    application.extra_env = {
        "XDG_CONFIG_HOME": str(tmp_path_factory.mktemp("xdg-config")),
        "TILILIX_DEBUG": "1",
    }
    application.start()
    yield application
    application.stop()


@pytest.fixture(scope="module")
def atspi(app):
    """AT-SPI helper bound to this module's instance."""
    helper = AtSpiHelper(app_name="tililix", pid=app.process.pid)
    helper.wait_for(lambda: helper.find_app() is not None, timeout=10.0, msg="app in AT-SPI")
    return helper


def _cli(app, *args, env_extra=None):
    """Run the tililix binary against the test instance (no inherited TILILIX_PANE)."""
    env = os.environ.copy()
    env["TILILIX_APP_ID"] = app.app_id
    env.pop("TILILIX_PANE", None)
    env.update(env_extra or {})
    return subprocess.run(
        [app.binary, *args], env=env, capture_output=True, text=True, timeout=10
    )


def _tabs(app):
    """`list tabs --json` rows."""
    result = _cli(app, "list", "tabs", "--json")
    assert result.returncode == 0, result.stderr
    return json.loads(result.stdout)


def _titles(app):
    """Effective titles of the first window's tabs, in strip order."""
    return [r["title"] for r in _tabs(app) if r["window"] == 1]


def _custom_titles(app):
    """The model's custom titles of the first window's tabs, in strip order."""
    ws = app.dump_workspace()
    return [ws["tabs"][tid]["meta"]["custom_title"] for tid in ws["windows"][0]["tabs"]]


def _wait(predicate, timeout=5.0, msg=""):
    """Poll `predicate` until it holds."""
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        if predicate():
            return
        time.sleep(0.1)
    raise AssertionError(f"timed out waiting for {msg}")


def _page_tab_named(atspi, name):
    """The tab bar's page tab whose accessible name is `name`, if shown."""
    atspi._app = None
    for tab in atspi.find_all_by_role("page_tab"):
        if (tab.get_name() or "") == name:
            return tab
    return None


@pytest.fixture(autouse=True)
def reset_state(app):
    """Back to one tab with no custom title, through the CLI."""
    yield
    rows = _tabs(app)
    keeper = rows[0]["focused_pane"]
    for row in rows[1:]:
        _cli(app, "close", "tab", "--pane", str(row["focused_pane"]))
    _wait(lambda: len(_tabs(app)) == 1, msg="the reset to one tab")
    _cli(app, "rename", "--clear", "--pane", str(keeper))


def _two_tabs(app):
    """Two tabs in window 1 (the second active); returns their pane numbers."""
    first = _tabs(app)[0]["focused_pane"]
    second = int(_cli(app, "tab", "--pane", str(first)).stdout)
    return first, second


def test_rename_changes_the_tab_label(app, atspi):
    """`tililix rename X` sets the custom title; the tab bar shows exactly X."""
    first, second = _two_tabs(app)
    result = _cli(app, "rename", "  build logs ", env_extra={"TILILIX_PANE": str(first)})
    assert result.returncode == 0, result.stderr
    assert result.stdout == "" and result.stderr == ""
    assert _custom_titles(app) == ["build logs", None]
    assert _titles(app)[0] == "build logs"
    atspi.wait_for(
        lambda: _page_tab_named(atspi, "build logs") is not None,
        timeout=3.0,
        msg="the page tab to show the new title",
    )


def test_rename_clear_restores_the_auto_title(app):
    """`--clear` drops the custom title; the tab shows its auto-title again."""
    first, _ = _two_tabs(app)
    auto = _titles(app)[0]
    assert _cli(app, "rename", "custom", "--pane", str(first)).returncode == 0
    assert _titles(app)[0] == "custom"
    result = _cli(app, "rename", "--clear", "--pane", str(first))
    assert result.returncode == 0, result.stderr
    assert _custom_titles(app) == [None, None]
    _wait(lambda: _titles(app)[0] == auto, msg="the auto-title to come back")


def test_rename_tab_n_renames_that_tab_of_the_target_window(app):
    """`--tab 2` from a pane of tab 1 renames tab 2, not the target's own tab."""
    first, second = _two_tabs(app)
    result = _cli(app, "rename", "--tab", "2", "other", "--pane", str(first))
    assert result.returncode == 0, result.stderr
    assert _custom_titles(app) == [None, "other"]
    assert [r["active"] for r in _tabs(app)] == [False, True], "the active tab is unchanged"


def test_rename_errors_and_their_exit_codes(app):
    """Usage mistakes exit 2 before any call; a missing tab or pane exits 1."""
    first = _tabs(app)[0]["focused_pane"]
    pane = ["--pane", str(first)]
    for args, message in [
        (["rename", *pane], "rename needs a TITLE, or --clear"),
        (["rename", "x", "--clear", *pane], "not both"),
        (["rename", "   ", *pane], "use --clear"),
        (["rename", "a\x1bb", *pane], "control characters"),
        (["rename", "a" * 129, *pane], "longer than 128 characters"),
        (["rename", "x"], "not inside a Tililix pane"),
    ]:
        result = _cli(app, *args)
        assert result.returncode == 2, args
        assert message in result.stderr, (args, result.stderr)
    missing = _cli(app, "rename", "x", "--tab", "9", *pane)
    assert missing.returncode == 1
    assert "error: no tab 9 in this window" in missing.stderr
    gone = _cli(app, "rename", "x", "--pane", "9999")
    assert gone.returncode == 1
    assert "error: no pane 9999" in gone.stderr
    assert _custom_titles(app) == [None]


def test_a_forged_rename_call_is_checked_by_the_instance(app):
    """A D-Bus peer skipping the client's checks still cannot store a control character."""
    first = _tabs(app)[0]["focused_pane"]
    result = subprocess.run(
        [
            "gdbus", "call", "--session", "--dest", app.app_id,
            "--object-path", "/" + app.app_id.replace(".", "/"),
            "--method", "dev.tililix.Tililix.Cli1.Rename",
            str(first), "{'title': <'a\\u001bb'>}",
        ],
        capture_output=True, text=True, timeout=10,
    )
    assert result.returncode != 0
    assert "control characters" in result.stderr
    assert _custom_titles(app) == [None]
