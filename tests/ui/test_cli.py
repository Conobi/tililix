"""CLI scenarios: `tililix` run as a separate process against the test instance.

Runs its own Tililix under a private XDG_CONFIG_HOME with default settings, so the scenarios
never depend on the developer's config; the state between tests is reset with
the CLI itself (`close`), not with key presses.
"""

import json
import os
import shlex
import subprocess
import time

import pytest

from helpers.app import APP_ID, TililixApp, default_config_home
from helpers.atspi import AtSpiHelper


@pytest.fixture(scope="module")
def app(tmp_path_factory):
    """A Tililix with default settings under a temporary XDG_CONFIG_HOME."""
    application = TililixApp()
    application.extra_env = {
        "XDG_CONFIG_HOME": default_config_home(tmp_path_factory.mktemp("xdg-config")),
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


def test_a_forwarded_command_never_probes_opengl(app):
    """Only the running instance needs OpenGL: with GL disabled, a command it handles still
    succeeds and shows no OpenGL alert."""
    result = _cli(app, "list", "--json", env_extra={"GDK_DISABLE": "gl"})
    assert result.returncode == 0, result.stderr
    assert "OpenGL" not in result.stderr
    assert json.loads(result.stdout)["windows"]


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
    """Back to one window, one tab, one unmaximized pane, through the CLI."""
    yield
    listed = _panes(app)
    keeper = _keeper(listed)
    for window in listed["windows"][1:]:
        _cli(app, "close", "window", "--pane", str(window["tabs"][0]["panes"][0]["pane"]))
    for pane in _all_panes({"windows": listed["windows"][:1]}):
        if pane != keeper:
            _cli(app, "close", "--pane", str(pane))
    _wait(lambda: _all_panes(_panes(app)) == [keeper], msg="the reset to one pane")
    if _panes(app)["windows"][0]["tabs"][0]["panes"][0]["maximized"]:
        _cli(app, "maximize", "--pane", str(keeper))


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


def test_a_tab_running_a_command_is_named_after_it(app):
    """`tab -e` titles the tab after the program, as Ghostty does, until it sets its own."""
    result = _cli(app, "tab", "--pane", "focused", "-e", "/usr/bin/sleep", "30")
    assert result.returncode == 0, result.stderr
    pane = int(result.stdout)
    tab = next(
        t
        for w in _panes(app)["windows"]
        for t in w["tabs"]
        if any(p["pane"] == pane for p in t["panes"])
    )
    assert tab["title"] == "sleep"
    assert _cli(app, "close", "--pane", str(pane)).returncode == 0


def test_list_json_matches_the_workspace(app):
    """`list --json` has the model's windows, tabs, active tabs and pane counts."""
    assert _cli(app, "split", "--pane", "focused").returncode == 0
    assert _cli(app, "tab", "--pane", "focused").returncode == 0
    listed = _panes(app)
    ws = app.dump_workspace()
    assert len(listed["windows"]) == len(ws["windows"])
    for window, model in zip(listed["windows"], ws["windows"]):
        assert [t["active"] for t in window["tabs"]] == [
            tid == model["active"] for tid in model["tabs"]
        ]
        assert [len(t["panes"]) for t in window["tabs"]] == [
            _leaf_count(ws["tabs"][tid]["layout"]["root"]) for tid in model["tabs"]
        ]
    human = _cli(app, "list").stdout
    assert human.startswith("window 1 (active)\n  tab 1 ")
    assert "(focused)" in human and "profile default" in human


def test_list_tabs_counts_panes_per_tab(app):
    """`list tabs` has one line per tab, no pane rows; `--json` is one flat row per tab."""
    first = _keeper(_panes(app))
    new = int(_cli(app, "split", "--pane", str(first)).stdout)
    tab = int(_cli(app, "tab", "--pane", str(first)).stdout)
    rows = json.loads(_cli(app, "list", "tabs", "--json").stdout)
    assert [(r["window"], r["tab"], r["active"], r["panes"], r["focused_pane"]) for r in rows] == [
        (1, 1, False, 2, new),
        (1, 2, True, 1, tab),
    ]
    human = _cli(app, "list", "tabs").stdout.splitlines()
    assert human[0] == "window 1 (active)"
    assert human[1].endswith(f"  2 panes, pane {new} focused")
    assert human[2].endswith(f"(active)  1 pane, pane {tab} focused")
    assert len(human) == 3


def test_a_script_builds_a_layout_by_number(app):
    """The documented scripting pattern: ids from split feed later --pane targets."""
    first = _keeper(_panes(app))
    a = _cli(app, "split", "right", "--pane", "focused").stdout.strip()
    b = _cli(app, "split", "down", "--pane", a, "-e", "sleep", "60").stdout.strip()
    # A new tab takes the window; focusing `a` must bring its tab back and
    # keep the focus on `a`, not on the pane the tab last had focused.
    assert _cli(app, "tab", "--pane", b).returncode == 0
    assert _cli(app, "focus", "--pane", a).returncode == 0
    time.sleep(0.5)
    assert [t["active"] for t in _panes(app)["windows"][0]["tabs"]] == [True, False]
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


def test_focus_tab_switches_by_position(app):
    """`focus --tab N` from a pane in another tab activates tab N of that window."""
    first = _keeper(_panes(app))
    other = _cli(app, "tab", "--pane", str(first)).stdout.strip()

    def active():
        return [t["active"] for t in _layout(app)["windows"][0]["tabs"]]

    assert active() == [False, True]
    result = _cli(app, "focus", "--tab", "1", env_extra={"TILILIX_PANE": other})
    assert result.returncode == 0, result.stderr
    _stays(lambda: active() == [True, False])
    assert _layout(app)["windows"][0]["tabs"][0]["panes"][0]["focused"]
    before = _layout(app)
    missing = _cli(app, "focus", "--tab", "9", env_extra={"TILILIX_PANE": other})
    assert missing.returncode == 1
    assert "error: no tab 9 in this window" in missing.stderr
    assert _layout(app) == before


def test_maximize_then_close_a_pane_by_number(app):
    """Numbers target panes; a closed pane's number is gone for good."""
    new = _cli(app, "split", "down", "--pane", "focused").stdout.strip()
    assert _cli(app, "maximize", "--pane", new).returncode == 0
    maximized = [p["maximized"] for p in _panes(app)["windows"][0]["tabs"][0]["panes"]]
    assert maximized == [False, True]
    assert _cli(app, "close", "--pane", new).returncode == 0
    _wait(lambda: int(new) not in _all_panes(_panes(app)), msg="the pane to close")
    result = _cli(app, "maximize", "--pane", new)
    assert result.returncode == 1
    assert f"error: no pane {new}" in result.stderr
    again = _cli(app, "split", "--pane", "focused").stdout.strip()
    assert int(again) > int(new), "numbers are never reused"


def test_targeting_errors_exit_2(app):
    """Outside a pane a verb needs --pane; a malformed id is a usage error."""
    result = _cli(app, "maximize")
    assert result.returncode == 2
    assert "error: not inside a Tililix pane; pass --pane ID or --pane focused" in result.stderr
    assert _cli(app, "maximize", "--pane", "abc").returncode == 2


def test_a_verb_without_an_instance_exits_3(app):
    """No owner for the bus name: exit 3, and nothing is started."""
    result = _cli(
        app, "maximize", "--pane", "1", env_extra={"TILILIX_APP_ID": f"{APP_ID}.Nobody"}
    )
    assert result.returncode == 3
    assert "error: Tililix is not running" in result.stderr


def test_pane_completion_lists_the_live_panes(app):
    """Shell completion of `--pane` offers `focused`, then every pane of the instance."""
    first = _keeper(_panes(app))
    assert _cli(app, "split", "--pane", str(first)).returncode == 0
    result = _cli(
        app, "--", "tililix", "maximize", "--pane", "", env_extra={"COMPLETE": "fish"}
    )
    assert result.returncode == 0 and result.stderr == ""
    offered = [line.split("\t")[0] for line in result.stdout.splitlines()]
    assert offered == ["focused", *map(str, _all_panes(_panes(app)))]


def _window_panes(listed, index):
    """(pane, focused) pairs of a window's active tab."""
    tab = next(t for t in listed["windows"][index]["tabs"] if t["active"])
    return [(p["pane"], p["focused"]) for p in tab["panes"]]


def _two_windows(app):
    """Window 1 with panes (p1, a), window 2 with (w3, w4), window 2 active and w4 focused."""
    p1 = _keeper(_panes(app))
    a = int(_cli(app, "split", "right", "--pane", str(p1)).stdout)
    assert _cli(app, "-e", "sleep", "300").returncode == 0
    _wait(lambda: len(_panes(app)["windows"]) == 2, msg="the second window")
    w3 = _panes(app)["windows"][1]["tabs"][0]["panes"][0]["pane"]
    w4 = int(_cli(app, "split", "right", "--pane", str(w3), "-e", "sleep", "300").stdout)
    time.sleep(0.5)
    return p1, a, w3, w4


def _stays(predicate, seconds=1.5):
    """`predicate` holds now and still holds after `seconds` (a late focus-in would undo it)."""
    assert predicate(), "right after the verb"
    time.sleep(seconds)
    assert predicate(), f"{seconds}s later"


def test_focus_moves_across_windows(app):
    """Focusing a pane in another window lands and stays on that pane."""
    p1, a, w3, w4 = _two_windows(app)
    assert _cli(app, "focus", "--pane", str(p1)).returncode == 0
    _stays(lambda: _window_panes(_panes(app), 0) == [(p1, True), (a, False)])
    assert _cli(app, "focus", "--pane", str(w3)).returncode == 0
    _stays(lambda: _window_panes(_panes(app), 1) == [(w3, True), (w4, False)])
    listed = _panes(app)
    assert [w["active"] for w in listed["windows"]] == [False, True]


def test_split_in_another_window_focuses_the_new_pane(app):
    """A split in a background window focuses the new pane there, not the old one."""
    p1, a, w3, w4 = _two_windows(app)
    new = int(_cli(app, "split", "down", "--pane", str(p1)).stdout)
    _stays(lambda: _window_panes(_panes(app), 0) == [(p1, False), (new, True), (a, False)])
    maximized = _cli(app, "maximize", "--pane", str(w3))
    assert maximized.returncode == 0
    _stays(lambda: _window_panes(_panes(app), 1) == [(w3, True), (w4, False)])


def _layout(app):
    """`list --json` without tab titles (a shell may retitle its tab at any time)."""
    listed = _panes(app)
    for window in listed["windows"]:
        for tab in window["tabs"]:
            tab.pop("title")
    return listed


def test_a_failed_verb_changes_nothing(app):
    """A focus refused on a maximized tab does not switch tabs first."""
    p1 = _keeper(_panes(app))
    b = int(_cli(app, "split", "--pane", str(p1)).stdout)
    assert _cli(app, "maximize", "--pane", str(b)).returncode == 0
    assert _cli(app, "tab", "--pane", str(b)).returncode == 0
    before = _layout(app)
    result = _cli(app, "focus", "--pane", str(p1))
    assert result.returncode == 1, "p1 is hidden while b is maximized"
    assert "maximized" in result.stderr
    assert _layout(app) == before


def test_maximize_a_lone_pane_is_refused(app):
    """A single-pane tab has nothing to maximize over: exit 1, nothing changes."""
    before = _layout(app)
    result = _cli(app, "maximize", "--pane", "focused")
    assert result.returncode == 1
    assert result.stderr == "error: only one pane in this tab\n"
    assert _layout(app) == before


def test_split_of_a_maximized_pane_restores_the_layout(app):
    """Splitting a maximized pane restores its tab first, so the tab never gets stuck."""
    p1 = _keeper(_panes(app))
    b = int(_cli(app, "split", "--pane", str(p1)).stdout)
    assert _cli(app, "maximize", "--pane", str(b)).returncode == 0
    result = _cli(app, "split", "down", "--pane", str(b))
    assert result.returncode == 0, result.stderr
    new = int(result.stdout)
    panes = _panes(app)["windows"][0]["tabs"][0]["panes"]
    assert [p["pane"] for p in panes] == [p1, b, new]
    assert [p["maximized"] for p in panes] == [False, False, False]
    assert [p["focused"] for p in panes] == [False, False, True]

def test_enter_that_moves_focus_does_not_repeat_in_the_origin_pane(app, tmp_path):
    """Enter on a focus-moving verb must not leave the origin pane repeating Enter.

    The verb moves the focus before the key is released, so the release
    reaches the new pane, never the origin one.
    The origin pane then runs `cat`, which records any Enter it still gets.
    """
    keeper = _keeper(_panes(app))
    assert _cli(app, "focus", "--pane", str(keeper)).returncode == 0
    time.sleep(0.5)
    out = tmp_path / "origin.out"
    out.write_text("")
    app.type_text(f"{shlex.quote(app.binary)} split right >/dev/null; cat > {shlex.quote(str(out))}")
    # No server-side auto-repeat: any repeat would be the app's own.
    subprocess.run(["xset", "r", "off"], check=True, timeout=5)
    subprocess.run(["xdotool", "keydown", "Return"], check=True, timeout=5)
    try:
        _wait(
            lambda: [p["focused"] for p in _panes(app)["windows"][0]["tabs"][0]["panes"]]
            == [False, True],
            msg="the split to take the focus while Enter is held",
        )
    finally:
        subprocess.run(["xdotool", "keyup", "Return"], check=True, timeout=5)
        subprocess.run(["xset", "r", "on"], check=True, timeout=5)
    time.sleep(1.5)
    assert out.read_text() == "", "the origin pane kept receiving Enter"
