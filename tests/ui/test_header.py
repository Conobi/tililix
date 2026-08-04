"""Header bar mode and visibility tests."""

from helpers.actions import KEYBINDS


def _count_terminal_panes(atspi):
    """Count accessible nodes matching 'Terminal pane' in name."""
    groups = atspi.find_all_by_role("grouping")
    return len([g for g in groups if "Terminal pane" in (g.get_name() or "")])


def test_single_pane_no_header(app, atspi):
    """A single-pane session has no visible pane headers."""
    toolbars = atspi.find_all_by_role("tool_bar")
    showing = [
        t
        for t in toolbars
        if "Pane header" in (t.get_name() or "") and atspi.is_showing(t)
    ]
    assert len(showing) == 0, f"Expected 0 showing headers in single pane, got {len(showing)}"


def test_split_shows_headers(app, atspi):
    """Splitting shows pane headers on both panes."""
    app.send_keys(KEYBINDS["session.add-right"])
    atspi.wait_for(lambda: _count_terminal_panes(atspi) == 2)

    toolbars = atspi.find_all_by_role("tool_bar")
    showing = [t for t in toolbars if "Pane header" in (t.get_name() or "") and atspi.is_showing(t)]
    assert len(showing) >= 2, f"Expected 2+ pane headers after split, got {len(showing)}"


def test_close_split_hides_header(app, atspi):
    """Closing the split hides pane headers."""
    app.send_keys(KEYBINDS["session.add-right"])
    atspi.wait_for(lambda: _count_terminal_panes(atspi) == 2)

    app.send_keys(KEYBINDS["terminal.close"])
    atspi.wait_for(lambda: _count_terminal_panes(atspi) == 1)

    def no_showing_headers():
        toolbars = atspi.find_all_by_role("tool_bar")
        showing = [
            t
            for t in toolbars
            if "Pane header" in (t.get_name() or "") and atspi.is_showing(t)
        ]
        return len(showing) == 0

    atspi.wait_for(no_showing_headers, msg="headers to hide after closing split")
