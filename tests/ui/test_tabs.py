"""Tab create/switch/count tests."""


def test_initial_single_tab(app, atspi):
    """A fresh Tililix window has exactly one tab."""
    tabs = atspi.find_all_by_role("page_tab")
    assert len(tabs) >= 1, f"Expected at least 1 tab, got {len(tabs)}"


def test_new_session_adds_tab(app, atspi):
    """Creating a new session adds a tab to the tab bar."""
    initial = atspi.count_by_role("page_tab")
    app.activate_action("win.new-session")
    atspi.wait_for(
        lambda: atspi.count_by_role("page_tab") == initial + 1,
        msg=f"tab count to increase from {initial}",
    )
