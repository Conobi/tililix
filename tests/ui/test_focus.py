"""Focus navigation tests."""

from helpers.actions import KEYBINDS


def _count_terminal_panes(atspi):
    """Count accessible nodes matching 'Terminal pane' in name."""
    groups = atspi.find_all_by_role("grouping")
    return len([g for g in groups if "Terminal pane" in (g.get_name() or "")])


def test_new_pane_gets_focus(app, atspi):
    """After splitting, the new pane has focus."""
    app.send_keys(KEYBINDS["session.add-right"])
    atspi.wait_for(lambda: _count_terminal_panes(atspi) == 2)

    groups = atspi.find_all_by_role("grouping")
    terminals = sorted(
        [g for g in groups if "Terminal pane" in (g.get_name() or "")],
        key=lambda g: g.get_name() or "",
    )
    assert len(terminals) == 2
    assert atspi.is_focused(terminals[1]), "New pane should have focus"


def test_focus_left(app, atspi):
    """Alt+Left moves focus to the left pane."""
    app.send_keys(KEYBINDS["session.add-right"])
    atspi.wait_for(lambda: _count_terminal_panes(atspi) == 2)

    app.send_keys(KEYBINDS["session.focus-left"])

    def left_pane_focused():
        groups = atspi.find_all_by_role("grouping")
        terminals = sorted(
            [g for g in groups if "Terminal pane" in (g.get_name() or "")],
            key=lambda g: g.get_name() or "",
        )
        return len(terminals) == 2 and atspi.is_focused(terminals[0])

    atspi.wait_for(left_pane_focused, msg="left pane to have focus after Alt+Left")
