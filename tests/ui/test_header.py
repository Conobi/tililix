"""Header bar mode and visibility tests."""

from helpers.actions import KEYBINDS


def _count_terminal_panes(atspi):
    """Count accessible nodes matching 'Terminal pane' in name."""
    groups = atspi.find_all_by_role("grouping")
    return len([g for g in groups if "Terminal pane" in (g.get_name() or "")])


def test_single_pane_no_header(app, atspi):
    """A single-pane tab has no visible pane headers."""
    toolbars = atspi.find_all_by_role("tool_bar")
    showing = [
        t
        for t in toolbars
        if "Pane header" in (t.get_name() or "") and atspi.is_showing(t)
    ]
    assert len(showing) == 0, f"Expected 0 showing headers in single pane, got {len(showing)}"


def _showing_headers(atspi):
    """Number of pane headers currently SHOWING."""
    toolbars = atspi.find_all_by_role("tool_bar")
    return len([t for t in toolbars if "Pane header" in (t.get_name() or "") and atspi.is_showing(t)])


def test_split_shows_headers(app, atspi):
    """Splitting pins the focused pane's header; hovering the other reveals its own.

    A multi-pane tab keeps only the focused pane's header always visible;
    an unfocused pane shows its header while the pointer is over it.
    """
    atspi.park_pointer()
    app.send_keys(KEYBINDS["pane.split-right"])
    atspi.wait_for(lambda: _count_terminal_panes(atspi) == 2)
    atspi.wait_for(lambda: _showing_headers(atspi) == 1, msg="the focused pane's header")

    focused = atspi.focused_terminal_pane()
    assert focused is not None, "a pane keeps keyboard focus after the split"
    unfocused = [p for p in atspi.showing_terminal_panes() if not atspi.is_focused(p)]
    assert len(unfocused) == 1, f"Expected one unfocused pane, got {len(unfocused)}"

    atspi.hover_node(unfocused[0])
    atspi.wait_for(lambda: _showing_headers(atspi) == 2, msg="the hovered pane's header")
    atspi.park_pointer()


def test_close_split_hides_header(app, atspi):
    """Closing the split hides pane headers."""
    app.send_keys(KEYBINDS["pane.split-right"])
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
