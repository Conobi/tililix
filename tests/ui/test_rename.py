"""Renaming a tab: `tililix rename`, and the rename popover (F2, menu, double-click).

Runs its own Tililix under a private XDG_CONFIG_HOME with default settings, like test_cli, so
the default F2 binding and the default titles are what the scenarios see.
"""

import json
import os
import subprocess
import time

import gi
import pytest

gi.require_version("Atspi", "2.0")
from gi.repository import Atspi  # noqa: E402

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
            "--method", f"{APP_ID}.Cli1.Rename",
            str(first), "{'title': <'a\\u001bb'>}",
        ],
        capture_output=True, text=True, timeout=10,
    )
    assert result.returncode != 0
    assert "control characters" in result.stderr
    assert _custom_titles(app) == [None]


def _entry(atspi):
    """The rename popover's entry, if it is open."""
    atspi._app = None
    return atspi.find_by_name("Tab title")


def _open_with_f2(app, atspi):
    """F2 in the focused terminal opens the rename popover.

    Waits for the tab strip to settle first: a popover anchored to a tab
    still sliding in is placed off-screen and closes at once.
    """
    atspi.wait_tab_strip_settled()
    atspi.wait_for(lambda: atspi.focused_terminal_pane() is not None, timeout=3.0,
                   msg="a focused terminal")
    app.send_keys("F2")
    atspi.wait_for(lambda: _entry(atspi) is not None, timeout=3.0, msg="the rename popover")


def _closes_and_refocuses(atspi):
    """The popover goes away and the terminal gets the keyboard back."""
    atspi.wait_for(lambda: _entry(atspi) is None, timeout=3.0, msg="the popover to close")
    atspi.wait_for(lambda: atspi.focused_terminal_pane() is not None, timeout=3.0,
                   msg="the focus back on the terminal")


def test_f2_type_enter_renames_the_active_tab(app, atspi):
    """F2 opens the popover with the title selected: typing replaces it, Enter applies."""
    _two_tabs(app)
    _open_with_f2(app, atspi)
    app.type_text("from f2")
    app.send_keys("Return")
    _closes_and_refocuses(atspi)
    assert _custom_titles(app) == [None, "from f2"]
    atspi.wait_for(lambda: _page_tab_named(atspi, "from f2") is not None, timeout=3.0,
                   msg="the page tab to show the new title")


def test_f2_works_on_a_lone_tab(app, atspi):
    """With the tab bar hidden the popover opens under the window title instead."""
    assert len(_tabs(app)) == 1
    _open_with_f2(app, atspi)
    app.type_text("solo")
    app.send_keys("Return")
    _closes_and_refocuses(atspi)
    assert _custom_titles(app) == ["solo"]


def test_escape_leaves_the_title_unchanged(app, atspi):
    """Escape cancels whatever was typed."""
    first, _ = _two_tabs(app)
    assert _cli(app, "rename", "keep me", "--tab", "2", "--pane", str(first)).returncode == 0
    _open_with_f2(app, atspi)
    app.type_text("discarded")
    app.send_keys("Escape")
    _closes_and_refocuses(atspi)
    assert _custom_titles(app) == [None, "keep me"]


def test_clicking_elsewhere_keeps_what_was_typed(app, atspi):
    """A click outside the popover applies the typed title, like Enter."""
    _two_tabs(app)
    _open_with_f2(app, atspi)
    app.type_text("clicked away")
    atspi.click_node(atspi.terminal_panes()[0])
    _closes_and_refocuses(atspi)
    assert _custom_titles(app) == [None, "clicked away"]


def test_clicking_elsewhere_drops_an_invalid_title(app, atspi):
    """Text the rules refuse is dropped on a click outside, not applied."""
    _two_tabs(app)
    _open_with_f2(app, atspi)
    app.type_text("a" * 129, delay=0.3)
    atspi.click_node(atspi.terminal_panes()[0])
    _closes_and_refocuses(atspi)
    assert _custom_titles(app) == [None, None]


def test_an_empty_entry_clears_the_title(app, atspi):
    """Enter on an emptied entry restores the automatic title."""
    first, _ = _two_tabs(app)
    assert _cli(app, "rename", "temporary", "--tab", "2", "--pane", str(first)).returncode == 0
    _open_with_f2(app, atspi)
    app.send_keys("BackSpace")
    app.send_keys("Return")
    _closes_and_refocuses(atspi)
    assert _custom_titles(app) == [None, None]


def test_a_too_long_title_is_refused_inline(app, atspi):
    """Past 128 characters the entry says why and Enter does nothing."""
    _two_tabs(app)
    _open_with_f2(app, atspi)
    app.type_text("a" * 129, delay=0.3)
    def flagged_invalid():
        entry = _entry(atspi)
        if entry is not None:
            entry.clear_cache()
        return entry is not None and entry.get_state_set().contains(
            Atspi.StateType.INVALID_ENTRY)

    atspi.wait_for(flagged_invalid, timeout=3.0, msg="the entry flagged invalid")
    app.send_keys("Return")
    time.sleep(0.3)
    assert _entry(atspi) is not None, "Enter must not close the popover"
    assert _custom_titles(app) == [None, None]
    app.send_keys("Escape")
    _closes_and_refocuses(atspi)


def test_rename_tab_from_the_tab_menu(app, atspi):
    """Right-click on a tab, "Rename Tab…", type, Enter: that tab is renamed."""
    _two_tabs(app)
    auto = _titles(app)[0]
    atspi.wait_for(lambda: _page_tab_named(atspi, auto) is not None, timeout=3.0,
                   msg="the first page tab")
    atspi.wait_tab_strip_settled()
    atspi.click_node(_page_tab_named(atspi, auto), button=3)
    items = []

    def menu_items():
        # GTK gives the menu's items no accessible name; "Rename Tab…" is the
        # first one, in its own section right under the context dots.
        atspi._app = None
        items[:] = atspi.find_all_by_role("menu_item")
        return len(items) >= 4

    atspi.wait_for(menu_items, timeout=3.0, msg="the tab menu")
    item = items[0]
    atspi.click_node(item)
    atspi.wait_for(lambda: _entry(atspi) is not None, timeout=3.0, msg="the rename popover")
    app.type_text("from menu")
    app.send_keys("Return")
    _closes_and_refocuses(atspi)
    assert _custom_titles(app)[0] == "from menu"


def test_double_click_on_a_tab_opens_the_popover(app, atspi):
    """A double-click on a tab opens the rename popover for that tab."""
    _two_tabs(app)
    auto = _titles(app)[0]
    atspi.wait_for(lambda: _page_tab_named(atspi, auto) is not None, timeout=3.0,
                   msg="the first page tab")
    atspi.wait_tab_strip_settled()
    x, y = atspi.screen_center(_page_tab_named(atspi, auto))
    subprocess.run(
        ["xdotool", "mousemove", str(x), str(y), "click", "--repeat", "2", "--delay", "80", "1"],
        check=True, timeout=5,
    )
    atspi.wait_for(lambda: _entry(atspi) is not None, timeout=3.0, msg="the rename popover")
    app.type_text("double")
    app.send_keys("Return")
    _closes_and_refocuses(atspi)
    assert _custom_titles(app)[0] == "double"


def test_double_click_on_the_single_tab_title_opens_the_popover(app, atspi):
    """With one tab (no tab bar), a double-click on the window title renames it."""
    pane = _tabs(app)[0]["focused_pane"]
    assert _cli(app, "rename", "solo", "--pane", str(pane)).returncode == 0

    def title_label():
        atspi._app = None
        # The collapsed tab bar keeps a label with the same name, far
        # off-screen; the window title's is the one on screen.
        return next((n for n in atspi.find_all_by_role("label")
                     if n.get_name() == "solo" and atspi.screen_center(n)[1] >= 0), None)

    atspi.wait_for(lambda: title_label() is not None, timeout=3.0, msg="the window title")
    x, y = atspi.screen_center(title_label())
    subprocess.run(
        ["xdotool", "mousemove", str(x), str(y), "click", "--repeat", "2", "--delay", "80", "1"],
        check=True, timeout=5,
    )
    atspi.wait_for(lambda: _entry(atspi) is not None, timeout=3.0, msg="the rename popover")
    app.type_text("double")
    app.send_keys("Return")
    _closes_and_refocuses(atspi)
    assert _custom_titles(app) == ["double"]
