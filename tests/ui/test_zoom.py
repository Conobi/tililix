"""Zoom scenarios: visibility, focus and refusals driven by the model's zoom.

GTK4 removes a hidden widget from the accessibility tree, so a zoomed
session exposes only its zoomed pane there; the hidden panes are read from
the model through `app.dump_workspace()` (TILILIX_DEBUG builds).
"""

import time

from helpers.actions import KEYBINDS

# The hidden pane's shell exits this long after the line is typed, leaving
# room to re-focus, split and zoom before it goes.
_EXIT_LINE = "sleep 4; exit"


def _active_session(app):
    """The model session shown by the first window."""
    ws = app.dump_workspace()
    active = ws["windows"][0]["active"]
    return ws["sessions"][active]


def _leaf_count(node):
    """Number of terminal leaves under a layout node."""
    if node["type"] == "terminal":
        return 1
    return _leaf_count(node["first"]) + _leaf_count(node["second"])


def _model_state(app):
    """(leaf count, zoomed pane id or None, focused pane id) of the active session."""
    session = _active_session(app)
    return (
        _leaf_count(session["layout"]["root"]),
        session.get("zoomed"),
        session["layout"]["focused"],
    )


def _split(app, atspi, expected):
    """Split right and wait until `expected` terminal panes are in the tree."""
    app.send_keys(KEYBINDS["session.add-right"])
    atspi.wait_for(
        lambda: len(atspi.terminal_panes()) == expected,
        msg=f"pane count to reach {expected}",
    )


def _zoomed_alone(app, atspi, total):
    """True when one pane shows and the model holds `total` leaves, zoomed."""
    if len(atspi.showing_terminal_panes()) != 1:
        return False
    leaves, zoomed, _ = _model_state(app)
    return leaves == total and zoomed is not None


def _zoom(app, atspi, total):
    """Toggle zoom on and wait until only the zoomed pane of `total` shows."""
    app.send_keys(KEYBINDS["session.toggle-zoom"])
    atspi.wait_for(
        lambda: _zoomed_alone(app, atspi, total),
        msg="exactly one pane showing after zoom, model zoomed",
    )


def _unzoom(app, atspi, showing):
    """Toggle zoom off and wait until `showing` panes show and the model agrees."""
    app.send_keys(KEYBINDS["session.toggle-zoom"])
    atspi.wait_for(
        lambda: len(atspi.showing_terminal_panes()) == showing
        and _model_state(app)[1] is None,
        msg=f"{showing} panes showing after unzoom, model un-zoomed",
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
    app.send_keys(KEYBINDS["session.focus-left"])
    atspi.wait_for(
        lambda: _focused_name(atspi) not in (None, right),
        msg="left pane focused",
    )
    app.run_shell_line(_EXIT_LINE)
    app.send_keys(KEYBINDS["session.focus-right"])
    atspi.wait_for(lambda: _focused_name(atspi) == right, msg="right pane focused")


def test_zoom_hides_sibling_and_unzoom_restores(app, atspi):
    """Zooming shows only the focused pane; toggling again restores both."""
    _split(app, atspi, 2)
    _zoom(app, atspi, 2)
    _unzoom(app, atspi, 2)


def test_split_refused_while_zoomed(app, atspi):
    """A split in a zoomed session is refused: the leaf count stays put."""
    _split(app, atspi, 2)
    _zoom(app, atspi, 2)
    app.send_keys(KEYBINDS["session.add-right"])
    time.sleep(0.7)
    leaves, zoomed, _ = _model_state(app)
    assert leaves == 2, "split must be refused while zoomed"
    assert zoomed is not None, "still zoomed after the refused split"
    assert len(atspi.showing_terminal_panes()) == 1
    _unzoom(app, atspi, 2)


def test_focus_cannot_leave_zoomed_pane(app, atspi):
    """Alt+Left while zoomed leaves focus on the zoomed pane."""
    _split(app, atspi, 2)
    _zoom(app, atspi, 2)
    app.send_keys(KEYBINDS["session.focus-left"])
    time.sleep(0.7)
    showing = atspi.showing_terminal_panes()
    assert len(showing) == 1
    assert atspi.is_focused(showing[0]), "focus must stay on the zoomed pane"
    _, zoomed, focused = _model_state(app)
    assert focused == zoomed, "the model's focus stays on the zoomed pane"
    _unzoom(app, atspi, 2)


def test_close_zoomed_pane_unzooms(app, atspi):
    """Closing the zoomed pane leaves the sibling showing and un-zoomed."""
    _split(app, atspi, 2)
    _zoom(app, atspi, 2)
    app.send_keys(KEYBINDS["terminal.close"])
    atspi.wait_for(
        lambda: len(atspi.showing_terminal_panes()) == 1 and _model_state(app)[:2] == (1, None),
        msg="one un-zoomed pane left",
    )
    # Un-zoomed: a split is accepted again and both panes show.
    _split(app, atspi, 2)
    assert len(atspi.showing_terminal_panes()) == 2


def test_hidden_pane_exit_keeps_zoom(app, atspi):
    """A shell exiting in a hidden pane closes it; the zoom is kept (3 panes)."""
    _split(app, atspi, 2)
    _arm_exit_in_left_pane(app, atspi)
    _split(app, atspi, 3)
    _zoom(app, atspi, 3)
    atspi.wait_for(
        lambda: _model_state(app)[0] == 2,
        timeout=8.0,
        msg="hidden pane to close after its shell exits",
    )
    leaves, zoomed, _ = _model_state(app)
    assert zoomed is not None, "zoom kept after a hidden pane closed"
    assert len(atspi.showing_terminal_panes()) == 1, "zoom kept: sibling stays hidden"
    _unzoom(app, atspi, 2)


def test_last_hidden_pane_exit_auto_unzooms(app, atspi):
    """When the only hidden pane exits, the session auto-unzooms (split accepted)."""
    _split(app, atspi, 2)
    _arm_exit_in_left_pane(app, atspi)
    _zoom(app, atspi, 2)
    atspi.wait_for(
        lambda: _model_state(app)[:2] == (1, None),
        timeout=8.0,
        msg="hidden pane to close and the session to auto-unzoom",
    )
    _split(app, atspi, 2)
    assert len(atspi.showing_terminal_panes()) == 2, "auto-unzoomed: split accepted"


def test_tab_switch_keeps_zoom(app, atspi):
    """Switching tabs away and back keeps the session zoomed and focused on z."""
    _split(app, atspi, 2)
    _zoom(app, atspi, 2)
    app.activate_action("win.new-session")
    atspi.wait_for(lambda: atspi.count_by_role("page_tab") == 2, msg="second tab")
    app.activate_action("win.switch-session-1")
    atspi.wait_for(
        lambda: _zoomed_alone(app, atspi, 2),
        msg="zoomed pane alone after switching back",
    )
    atspi.wait_for(
        lambda: atspi.is_focused(atspi.showing_terminal_panes()[0]),
        msg="zoomed pane focused after switching back",
    )
    _unzoom(app, atspi, 2)
