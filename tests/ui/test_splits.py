"""Split/close/pane count tests."""

from helpers.actions import KEYBINDS


def _count_terminal_panes(atspi):
    """Count accessible nodes matching 'Terminal pane' in name."""
    groups = atspi.find_all_by_role("grouping")
    return len([g for g in groups if "Terminal pane" in (g.get_name() or "")])


def test_split_right_creates_pane(app, atspi):
    """Splitting right produces two terminal panes."""
    app.send_keys(KEYBINDS["pane.split-right"])
    atspi.wait_for(
        lambda: _count_terminal_panes(atspi) == 2,
        msg="pane count to reach 2 after split-right",
    )


def test_split_down_creates_pane(app, atspi):
    """Splitting down produces two terminal panes."""
    app.send_keys(KEYBINDS["pane.split-down"])
    atspi.wait_for(
        lambda: _count_terminal_panes(atspi) == 2,
        msg="pane count to reach 2 after split-down",
    )


def test_close_pane_returns_single(app, atspi):
    """Closing one pane of a split returns to a single pane."""
    app.send_keys(KEYBINDS["pane.split-right"])
    atspi.wait_for(lambda: _count_terminal_panes(atspi) == 2)

    app.send_keys(KEYBINDS["terminal.close"])
    atspi.wait_for(
        lambda: _count_terminal_panes(atspi) == 1,
        msg="pane count to return to 1 after close",
    )


def test_nested_splits(app, atspi):
    """Three splits, one nested in another, produce four terminal panes.

    They build a 2x2 grid: a third split-right in a row would leave panes
    under the split floor in the test window, and be refused.
    """
    steps = [
        ["pane.split-right"],
        ["pane.split-down"],
        ["pane.focus-left", "pane.split-down"],
    ]
    for i, keys in enumerate(steps):
        expected = i + 2
        for key in keys:
            app.send_keys(KEYBINDS[key])
        atspi.wait_for(
            lambda e=expected: _count_terminal_panes(atspi) == e,
            msg=f"pane count to reach {expected} after split {i + 1}",
        )
