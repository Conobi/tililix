"""Context scope scenarios: one tab-wide indicator vs per-pane badges.

Two harness facts shape these scenarios: the dot popover stays open after a
pick (a second right-click would only dismiss it, so Escape closes it
first), and a pane's badge lives in its pane header, so it shows only while
that header is up: always for the focused pane, on hover for the others.
"""

import time

from helpers.actions import KEYBINDS


def _pick_dot(app, atspi, name="Rose"):
    """Click the named dot in the open popover, then close the popover.

    An AT-SPI action runs `GtkButton::activate`, which emits `clicked` only
    after GTK's 250 ms activate timeout and drops it if the button is unmapped
    first, so the popover is closed only after that timeout has passed.
    """
    atspi.wait_for(lambda: atspi.find_button(name) is not None, msg=f"'{name}' dot")
    atspi.do_action(atspi.find_button(name))
    time.sleep(0.5)
    app.send_keys("Escape")
    atspi.wait_for(lambda: atspi.find_button(name) is None, msg="popover closed")
    # Keybinds are dispatched by the terminal's key controller, so focus must
    # come back to a terminal once the popover is gone.
    atspi.wait_for(
        lambda: atspi.focused_terminal_pane() is not None,
        msg="terminal focus restored after the popover closed",
    )


def _title_label(atspi):
    """The window title label ("Tililix"), or None."""
    for label in atspi.find_all_by_role("label"):
        if (label.get_name() or "") == "Tililix":
            return label
    return None


def _showing_images(atspi, name):
    """Showing IMAGE nodes with accessible name `name`."""
    return [i for i in atspi.named_images(name) if atspi.is_showing(i)]


def _unnamed_showing_images(atspi):
    """Showing IMAGE nodes without a name — the tab badge is one (the tab's indicator)."""
    return [
        i for i in atspi.find_all_by_role("image")
        if not (i.get_name() or "") and atspi.is_showing(i)
    ]


def _badges_under_hover(atspi):
    """Most pane badges showing at once while each pane header is hovered in turn.

    The focused pane's header stays up without the pointer, so its badge shows
    under every hover: a sum would count it once per pane.
    """
    most = 0
    for pane in atspi.showing_terminal_panes():
        atspi.hover_node(pane)
        most = max(most, len(_showing_images(atspi, "Context badge")))
    atspi.park_pointer()
    return most


def _selected_tab(atspi):
    """The second (selected) tab in the tab bar, or None.

    The tab itself is the click target, not its title label: libadwaita's
    fading label is allocated at its full natural width, so a long title's
    label reports a centre past the tab's end.
    """
    tabs = atspi.page_tabs()
    return tabs[1] if len(tabs) >= 2 else None


def test_tab_context_shows_title_mark_not_badges(app, atspi):
    """A tab-scope context draws the title mark and no pane badge."""
    app.send_keys(KEYBINDS["pane.split-right"])
    atspi.wait_for(lambda: len(atspi.terminal_panes()) == 2)
    atspi.wait_for(lambda: _title_label(atspi) is not None, msg="window title")
    atspi.click_node(_title_label(atspi), button=3)
    _pick_dot(app, atspi)
    atspi.wait_for(
        lambda: len(_showing_images(atspi, "Tab context mark")) == 1,
        msg="tab context mark showing",
    )
    assert _badges_under_hover(atspi) == 0, "no pane badge for tab scope"
    # Toggle off so later tests start clean.
    atspi.click_node(_title_label(atspi), button=3)
    _pick_dot(app, atspi)
    atspi.wait_for(
        lambda: _showing_images(atspi, "Tab context mark") == [],
        msg="mark hidden after toggle-off",
    )


def test_tab_context_badges_its_tab(app, atspi):
    """With two tabs, a tab-scope context adds one badge icon to its tab."""
    app.activate_action("win.new-tab")
    atspi.wait_for(lambda: atspi.count_by_role("page_tab") == 2, msg="second tab")
    atspi.wait_tab_strip_settled()
    baseline = len(_unnamed_showing_images(atspi))
    atspi.click_node(_selected_tab(atspi), button=3)
    _pick_dot(app, atspi)
    atspi.wait_for(
        lambda: len(_unnamed_showing_images(atspi)) == baseline + 1,
        msg="one tab badge icon appears",
    )
    atspi.click_node(_selected_tab(atspi), button=3)
    _pick_dot(app, atspi)
    atspi.wait_for(
        lambda: len(_unnamed_showing_images(atspi)) == baseline,
        msg="tab badge icon hidden after toggle-off",
    )


def test_terminal_menu_clears_the_colour_of_a_one_pane_tab(app, atspi):
    """Re-picking the shown dot from the terminal menu clears a one-pane tab.

    The model stores a one-pane tab's colour on the tab, so the pane menu once
    found nothing to clear on the pane and kept the colour.
    """
    atspi.wait_for(lambda: len(atspi.terminal_panes()) == 1, msg="one pane")
    assert _showing_images(atspi, "Tab context mark") == [], "starts uncoloured"
    pane = atspi.showing_terminal_panes()[0]
    atspi.click_node(pane, button=3)
    _pick_dot(app, atspi)
    atspi.wait_for(
        lambda: len(_showing_images(atspi, "Tab context mark")) == 1,
        msg="the pane colour shows as the tab's",
    )
    atspi.click_node(atspi.showing_terminal_panes()[0], button=3)
    _pick_dot(app, atspi)
    atspi.wait_for(
        lambda: _showing_images(atspi, "Tab context mark") == [],
        msg="mark hidden after toggle-off from the terminal menu",
    )


def test_pane_context_badges_its_pane_and_marks_the_tab(app, atspi):
    """A pane-scope context draws that pane's badge, and the tab mark shows it.

    The single-tab title mark sums up the colours of the tab's panes, so one
    coloured pane among two puts its colour there too.
    """
    app.send_keys(KEYBINDS["pane.split-right"])
    atspi.wait_for(lambda: len(atspi.terminal_panes()) == 2)
    target = atspi.focused_terminal_pane() or atspi.showing_terminal_panes()[0]
    target_name = target.get_name()
    atspi.click_node(target, button=3)
    _pick_dot(app, atspi)
    # Only the focused pane's header stays up unhovered, so with the pointer
    # parked the one showing badge is the target's.
    atspi.park_pointer()
    atspi.wait_for(
        lambda: len(_showing_images(atspi, "Context badge")) == 1,
        msg="the focused target's badge showing in its header",
    )
    assert _badges_under_hover(atspi) == 1, "hovering the other pane shows no second badge"
    atspi.wait_for(
        lambda: len(_showing_images(atspi, "Tab context mark")) == 1,
        msg="the tab mark showing the pane's colour",
    )
    # Toggle off so later tests start clean.
    pane = next(p for p in atspi.terminal_panes() if p.get_name() == target_name)
    atspi.click_node(pane, button=3)
    _pick_dot(app, atspi)
    atspi.wait_for(
        lambda: _showing_images(atspi, "Tab context mark") == [],
        msg="mark hidden after toggle-off",
    )
