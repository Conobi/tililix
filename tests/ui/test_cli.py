"""CLI scenarios: `tililix` run as a separate process against the test instance.

Runs its own Tililix under a private, empty XDG_CONFIG_HOME, so the scenarios
never depend on the developer's config; the state between tests is reset with
the CLI itself (`close`), not with key presses.
"""

import json
import os
import shlex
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
    """Run the tililix binary against the test instance and capture its output.

    `TILILIX_PANE` is dropped so a developer running the suite from inside a
    Tililix pane does not leak their pane into the scenario.
    """
    env = os.environ.copy()
    env["TILILIX_APP_ID"] = app.app_id
    env.pop("TILILIX_PANE", None)
    env.update(env_extra or {})
    return subprocess.run(
        [app.binary, *args], env=env, capture_output=True, text=True, timeout=10
    )


def _window_count(app):
    """Number of windows in the model."""
    return len(app.dump_workspace()["windows"])


def _shows_title(atspi, title):
    """Whether any window shows `title` (a lone tab has no tab bar, so this
    looks for the header's title label rather than a page tab)."""
    atspi._app = None
    return atspi.find_by_name(title) is not None


def test_bare_tililix_forwards_a_titled_window(app, atspi):
    """A second `tililix` hands its request to the running instance and exits 0 silently."""
    result = _cli(app, "--title", "cli-window", "-e", "sleep", "3")
    assert result.returncode == 0, result.stderr
    assert result.stdout == ""
    atspi.wait_for(lambda: _window_count(app) == 2, timeout=3.0, msg="the forwarded window")
    atspi.wait_for(lambda: _shows_title(atspi, "cli-window"), timeout=3.0, msg="its custom title")
    # `sleep 3` exits, closing the only pane and so the window.
    atspi.wait_for(lambda: _window_count(app) == 1, timeout=6.0, msg="the window to close with its program")


def test_an_unknown_program_fails_before_any_window(app):
    """`-e` is resolved before the model changes: exit 1, no window."""
    result = _cli(app, "-e", "tililix-no-such-command")
    assert result.returncode == 1
    assert "command not found: tililix-no-such-command" in result.stderr
    assert _window_count(app) == 1


def _panes(app):
    """`list --json` parsed."""
    result = _cli(app, "list", "--json")
    assert result.returncode == 0, result.stderr
    return json.loads(result.stdout)


def _all_panes(listed):
    """Every pane number in a `list --json` document, in order."""
    return [p["pane"] for w in listed["windows"] for t in w["tabs"] for p in t["panes"]]


def _keeper(listed):
    """The pane that survives a reset: the first one of the first window."""
    return listed["windows"][0]["tabs"][0]["panes"][0]["pane"]


def _wait(predicate, timeout=5.0, msg=""):
    """Poll `predicate` until it holds (no AT-SPI needed)."""
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        if predicate():
            return
        time.sleep(0.1)
    raise AssertionError(f"timed out waiting for {msg}")


@pytest.fixture(autouse=True)
def reset_state(app):
    """Back to one window, one tab, one unzoomed pane, through the CLI."""
    yield
    listed = _panes(app)
    keeper = _keeper(listed)
    for window in listed["windows"][1:]:
        _cli(app, "close", "window", "--pane", str(window["tabs"][0]["panes"][0]["pane"]))
    for pane in _all_panes({"windows": listed["windows"][:1]}):
        if pane != keeper:
            _cli(app, "close", "--pane", str(pane))
    _wait(lambda: _all_panes(_panes(app)) == [keeper], msg="the reset to one pane")
    if _panes(app)["windows"][0]["tabs"][0]["panes"][0]["zoomed"]:
        _cli(app, "zoom", "--pane", str(keeper))


def _leaf_count(node):
    """Number of terminal leaves under a layout node."""
    if node["type"] == "terminal":
        return 1
    return _leaf_count(node["first"]) + _leaf_count(node["second"])


def test_split_from_inside_a_pane_prints_the_new_pane(app, tmp_path):
    """Inside a pane, `$TILILIX_PANE` is the default target, and a split prints the new id."""
    out, env_out = tmp_path / "split.out", tmp_path / "pane.out"
    script = (
        f"echo \"$TILILIX_PANE\" > {shlex.quote(str(env_out))}; "
        f"{shlex.quote(app.binary)} split right > {shlex.quote(str(out))}; exec sleep 60"
    )
    result = _cli(app, "tab", "--pane", "focused", "-e", "sh", "-c", script)
    assert result.returncode == 0, result.stderr
    tab_pane = int(result.stdout)
    _wait(lambda: out.exists() and out.read_text().strip().isdigit(), msg="the new pane id")
    assert int(env_out.read_text()) == tab_pane, "the child sees its own pane number"
    new = int(out.read_text())
    assert new > tab_pane
    tab = next(t for t in _panes(app)["windows"][0]["tabs"] if t["active"])
    assert [p["pane"] for p in tab["panes"]] == [tab_pane, new]
    assert [p["focused"] for p in tab["panes"]] == [False, True], "the new pane gets focus"


def test_tab_on_the_focused_pane_adds_a_titled_tab(app):
    """`tab --pane focused` opens an active tab after the focused one and prints its pane."""
    result = _cli(app, "tab", "--pane", "focused", "--title", "cli-tab")
    assert result.returncode == 0, result.stderr
    assert result.stdout.strip().isdigit() and result.stdout.endswith("\n")
    tabs = _panes(app)["windows"][0]["tabs"]
    assert [t["title"] for t in tabs][1] == "cli-tab"
    assert [t["active"] for t in tabs] == [False, True]
    assert tabs[1]["panes"][0]["pane"] == int(result.stdout)


def test_list_json_matches_the_workspace(app):
    """`list --json` has the model's windows, tabs, active tabs and pane counts."""
    assert _cli(app, "split", "--pane", "focused").returncode == 0
    assert _cli(app, "tab", "--pane", "focused").returncode == 0
    listed = _panes(app)
    ws = app.dump_workspace()
    assert len(listed["windows"]) == len(ws["windows"])
    for window, model in zip(listed["windows"], ws["windows"]):
        assert [t["active"] for t in window["tabs"]] == [
            sid == model["active"] for sid in model["sessions"]
        ]
        assert [len(t["panes"]) for t in window["tabs"]] == [
            _leaf_count(ws["sessions"][sid]["layout"]["root"]) for sid in model["sessions"]
        ]
    human = _cli(app, "list").stdout
    assert human.startswith("window 1 (active)\n  tab 1 ")
    assert "(focused)" in human and "profile default" in human


def test_a_script_builds_a_layout_by_number(app):
    """The documented scripting pattern: ids from split feed later --pane targets."""
    first = _keeper(_panes(app))
    a = _cli(app, "split", "right", "--pane", "focused").stdout.strip()
    b = _cli(app, "split", "down", "--pane", a, "-e", "sleep", "60").stdout.strip()
    assert _cli(app, "focus", "--pane", a).returncode == 0
    panes = _panes(app)["windows"][0]["tabs"][0]["panes"]
    assert [(p["pane"], p["focused"]) for p in panes] == [
        (first, False),
        (int(a), True),
        (int(b), False),
    ]
    assert _cli(app, "focus", "down", "--pane", a).returncode == 0
    assert [p["focused"] for p in _panes(app)["windows"][0]["tabs"][0]["panes"]][2]
    result = _cli(app, "focus", "left", "--pane", str(first))
    assert result.returncode == 1
    assert f"error: no pane to the left of {first}" in result.stderr


def test_zoom_then_close_a_pane_by_number(app):
    """Numbers target panes; a closed pane's number is gone for good."""
    new = _cli(app, "split", "down", "--pane", "focused").stdout.strip()
    assert _cli(app, "zoom", "--pane", new).returncode == 0
    zoomed = [p["zoomed"] for p in _panes(app)["windows"][0]["tabs"][0]["panes"]]
    assert zoomed == [False, True]
    assert _cli(app, "close", "--pane", new).returncode == 0
    _wait(lambda: int(new) not in _all_panes(_panes(app)), msg="the pane to close")
    result = _cli(app, "zoom", "--pane", new)
    assert result.returncode == 1
    assert f"error: no pane {new}" in result.stderr
    again = _cli(app, "split", "--pane", "focused").stdout.strip()
    assert int(again) > int(new), "numbers are never reused"


def test_targeting_errors_exit_2(app):
    """Outside a pane a verb needs --pane; a malformed id is a usage error."""
    result = _cli(app, "zoom")
    assert result.returncode == 2
    assert "error: not inside a Tililix pane; pass --pane ID or --pane focused" in result.stderr
    assert _cli(app, "zoom", "--pane", "abc").returncode == 2


def test_a_verb_without_an_instance_exits_3(app):
    """No owner for the bus name: exit 3, and nothing is started."""
    result = _cli(
        app, "zoom", "--pane", "1", env_extra={"TILILIX_APP_ID": "dev.tililix.Tililix.Nobody"}
    )
    assert result.returncode == 3
    assert "error: Tililix is not running" in result.stderr
