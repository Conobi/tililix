"""Maximize scenarios: visibility, focus and refusals driven by the model's maximized pane.

GTK4 removes a hidden widget from the accessibility tree, so a maximized
tab exposes only its maximized pane there; the hidden panes are read from
the model through `app.dump_workspace()` (TILILIX_DEBUG builds).
"""

import time

import gi

gi.require_version("Atspi", "2.0")
from gi.repository import Atspi  # noqa: E402

from helpers.actions import KEYBINDS

# The hidden pane's shell exits this long after the line is typed, leaving
# room to re-focus, split and maximize before it goes.
_EXIT_LINE = "sleep 4; exit"


def _active_tab(app):
    """The model tab shown by the first window."""
    ws = app.dump_workspace()
    active = ws["windows"][0]["active"]
    return ws["tabs"][active]


def _leaf_count(node):
    """Number of terminal leaves under a layout node."""
    if node["type"] == "terminal":
        return 1
    return _leaf_count(node["first"]) + _leaf_count(node["second"])


def _model_state(app):
    """(leaf count, maximized pane id or None, focused pane id) of the active tab."""
    tab = _active_tab(app)
    return (
        _leaf_count(tab["layout"]["root"]),
        tab.get("maximized"),
        tab["layout"]["focused"],
    )


def _rightmost_focused(atspi, expected):
    """True when `expected` panes are laid out side by side and the rightmost has the focus.

    A split's pane enters the tree before it is allocated and before the
    focus moves to it; reading the focused pane then would name the old one.
    """
    panes = atspi.terminal_panes()
    if len(panes) != expected:
        return False
    rects = [p.get_extents(Atspi.CoordType.WINDOW) for p in panes]
    if any(r.width <= 0 for r in rects) or len({r.x for r in rects}) != expected:
        return False
    return atspi.is_focused(max(zip(rects, panes), key=lambda rp: rp[0].x)[1])


def _split(app, atspi, expected):
    """Split right and wait until `expected` panes show and the new, rightmost one has the focus.

    Keybinds reach only a focused terminal, so the key goes out once a pane
    has the focus. After a pane closes the survivor gets it back from an
    idle callback; when it never does, this fails naming that, rather than
    as a split that did not happen.
    """
    atspi.wait_for(
        lambda: atspi.focused_terminal_pane() is not None,
        msg="a terminal focused before splitting",
    )
    app.send_keys(KEYBINDS["pane.split-right"])
    atspi.wait_for(
        lambda: _rightmost_focused(atspi, expected),
        msg=f"{expected} panes, the new one focused",
    )


def _maximized_alone(app, atspi, total):
    """True when one pane shows and the model holds `total` leaves, maximized."""
    if len(atspi.showing_terminal_panes()) != 1:
        return False
    leaves, maximized, _ = _model_state(app)
    return leaves == total and maximized is not None


def _maximize(app, atspi, total):
    """Toggle maximize on and wait until only the maximized pane of `total` shows."""
    app.send_keys(KEYBINDS["tab.toggle-maximize"])
    atspi.wait_for(
        lambda: _maximized_alone(app, atspi, total),
        msg="exactly one pane showing after maximize, model maximized",
    )


def _unmaximize(app, atspi, showing):
    """Toggle maximize off and wait until `showing` panes show and the model agrees."""
    app.send_keys(KEYBINDS["tab.toggle-maximize"])
    atspi.wait_for(
        lambda: len(atspi.showing_terminal_panes()) == showing
        and _model_state(app)[1] is None,
        msg=f"{showing} panes showing after unmaximize, model un-maximized",
    )


def _focused_name(atspi):
    """Accessible name of the focused terminal pane, or None."""
    pane = atspi.focused_terminal_pane()
    return pane.get_name() if pane is not None else None


def _arm_exit_in_left_pane(app, atspi):
    """From a two-pane split, make the left pane's shell exit soon, refocus right.

    The right pane is the focused one after the split; the left pane is
    whichever one takes focus on Alt+Left (the accessibility tree does not
    list panes in layout order).
    """
    right = _focused_name(atspi)
    assert right is not None, "the new pane has focus after the split"
    app.send_keys(KEYBINDS["pane.focus-left"])
    atspi.wait_for(
        lambda: _focused_name(atspi) not in (None, right),
        msg="left pane focused",
    )
    app.run_shell_line(_EXIT_LINE)
    app.send_keys(KEYBINDS["pane.focus-right"])
    atspi.wait_for(lambda: _focused_name(atspi) == right, msg="right pane focused")


def test_maximize_hides_sibling_and_unmaximize_restores(app, atspi):
    """Maximizing shows only the focused pane; toggling again restores both."""
    _split(app, atspi, 2)
    _maximize(app, atspi, 2)
    _unmaximize(app, atspi, 2)


def test_split_while_maximized_restores_then_splits(app, atspi):
    """A split in a maximized tab restores the layout, then adds the pane."""
    _split(app, atspi, 2)
    _maximize(app, atspi, 2)
    app.send_keys(KEYBINDS["pane.split-right"])
    atspi.wait_for(
        lambda: len(atspi.showing_terminal_panes()) == 3 and _model_state(app)[:2] == (3, None),
        msg="three panes showing, model restored",
    )


def test_maximize_a_lone_pane_does_nothing(app, atspi):
    """The toggle on a single-pane tab changes nothing, so nothing can get stuck."""
    before = _model_state(app)
    assert before[:2] == (1, None)
    app.send_keys(KEYBINDS["tab.toggle-maximize"])
    time.sleep(0.7)
    assert _model_state(app) == before
    _split(app, atspi, 2)


def test_focus_cannot_leave_maximized_pane(app, atspi):
    """Alt+Left while maximized leaves focus on the maximized pane."""
    _split(app, atspi, 2)
    _maximize(app, atspi, 2)
    _, maximized, _ = _model_state(app)
    name = _focused_name(atspi)
    app.send_keys(KEYBINDS["pane.focus-left"])
    # Keys are handled in order: once the toggle that follows has
    # restored the layout, the refused Alt+Left has been handled too.
    _unmaximize(app, atspi, 2)
    assert _model_state(app)[2] == maximized, "the model's focus stayed on the maximized pane"
    atspi.wait_for(lambda: _focused_name(atspi) == name, msg="focus still on the maximized pane")


def test_close_maximized_pane_unmaximizes(app, atspi):
    """Closing the maximized pane leaves the sibling showing and un-maximized."""
    _split(app, atspi, 2)
    _maximize(app, atspi, 2)
    app.send_keys(KEYBINDS["terminal.close"])
    atspi.wait_for(
        lambda: len(atspi.showing_terminal_panes()) == 1 and _model_state(app)[:2] == (1, None),
        msg="one un-maximized pane left",
    )
    # Un-maximized: a split is accepted again and both panes show.
    _split(app, atspi, 2)
    assert len(atspi.showing_terminal_panes()) == 2


def test_hidden_pane_exit_keeps_maximize(app, atspi):
    """A shell exiting in a hidden pane closes it; the tab stays maximized (3 panes)."""
    _split(app, atspi, 2)
    _arm_exit_in_left_pane(app, atspi)
    _split(app, atspi, 3)
    _maximize(app, atspi, 3)
    atspi.wait_for(
        lambda: _model_state(app)[0] == 2,
        timeout=8.0,
        msg="hidden pane to close after its shell exits",
    )
    leaves, maximized, _ = _model_state(app)
    assert maximized is not None, "maximize kept after a hidden pane closed"
    assert len(atspi.showing_terminal_panes()) == 1, "maximize kept: sibling stays hidden"
    _unmaximize(app, atspi, 2)


def test_last_hidden_pane_exit_auto_unmaximizes(app, atspi):
    """When the only hidden pane exits, the tab auto-unmaximizes (split accepted)."""
    _split(app, atspi, 2)
    _arm_exit_in_left_pane(app, atspi)
    _maximize(app, atspi, 2)
    atspi.wait_for(
        lambda: _model_state(app)[:2] == (1, None),
        timeout=8.0,
        msg="hidden pane to close and the tab to auto-unmaximize",
    )
    _split(app, atspi, 2)
    assert len(atspi.showing_terminal_panes()) == 2, "auto-unmaximized: split accepted"


def test_tab_switch_keeps_maximize(app, atspi):
    """Switching tabs away and back keeps the tab maximized and focused on z."""
    _split(app, atspi, 2)
    _maximize(app, atspi, 2)
    app.activate_action("win.new-tab")
    atspi.wait_for(lambda: atspi.count_by_role("page_tab") == 2, msg="second tab")
    app.activate_action("win.switch-tab-1")
    atspi.wait_for(
        lambda: _maximized_alone(app, atspi, 2),
        msg="maximized pane alone after switching back",
    )
    atspi.wait_for(
        lambda: atspi.is_focused(atspi.showing_terminal_panes()[0]),
        msg="maximized pane focused after switching back",
    )
    _unmaximize(app, atspi, 2)
