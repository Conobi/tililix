"""Tab create/switch/count tests.

A one-tab window hides the tab bar and shows the window title instead, so
the bar has no page tabs to count until a second tab reveals it. Tab counts
therefore come from the model; the bar is checked for what it shows.
"""


def _model_tab_count(app):
    """Tabs in the first window, read from the workspace model."""
    return len(app.dump_workspace()["windows"][0]["tabs"])


def test_initial_single_tab(app, atspi):
    """A fresh Tililix window has exactly one tab, and no tab bar to show it."""
    assert _model_tab_count(app) == 1
    assert atspi.page_tabs() == [], "a lone tab keeps the tab bar hidden"


def test_new_tab_adds_tab(app, atspi):
    """Creating a new tab adds a tab, and the revealed bar shows both."""
    initial = _model_tab_count(app)
    app.activate_action("win.new-tab")
    atspi.wait_for(
        lambda: _model_tab_count(app) == initial + 1,
        msg=f"tab count to increase from {initial}",
    )
    atspi.wait_for(
        lambda: len(atspi.page_tabs()) == initial + 1,
        msg="the tab bar to show every tab",
    )
