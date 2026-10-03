"""Focus navigation tests.

Panes are told apart by where they sit, not by name: the "Terminal pane N"
numbers follow the panes' internal ids, which are random, so after a split
the new pane is as likely to be number 1 as number 2.
"""

import gi

gi.require_version("Atspi", "2.0")
from gi.repository import Atspi  # noqa: E402

from helpers.actions import KEYBINDS


def _left_and_right(atspi):
    """The two terminal panes ordered left to right, or None while there are not two."""
    panes = atspi.terminal_panes()
    if len(panes) != 2:
        return None
    return sorted(panes, key=lambda p: p.get_extents(Atspi.CoordType.WINDOW).x)


def _focused_side(atspi):
    """0 when the left pane has the focus, 1 for the right one, None otherwise."""
    panes = _left_and_right(atspi)
    if panes is None:
        return None
    focused = [i for i, p in enumerate(panes) if atspi.is_focused(p)]
    return focused[0] if len(focused) == 1 else None


def _split_right(app, atspi):
    """Split right and wait until the new, right-hand pane alone has the focus."""
    app.send_keys(KEYBINDS["pane.split-right"])
    atspi.wait_for(lambda: _focused_side(atspi) == 1, msg="the new right pane to take the focus")


def test_new_pane_gets_focus(app, atspi):
    """After splitting, the new pane has focus, and the old one no longer does."""
    _split_right(app, atspi)


def test_focus_left(app, atspi):
    """Alt+Left moves focus to the left pane."""
    _split_right(app, atspi)
    app.send_keys(KEYBINDS["pane.focus-left"])
    atspi.wait_for(
        lambda: _focused_side(atspi) == 0,
        msg="left pane to have focus after Alt+Left",
    )
