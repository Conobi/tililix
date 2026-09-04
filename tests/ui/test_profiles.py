"""Profile entry points: hold-to-pick, chosen profile in the model, CRUD round trip.

Runs its own Tililix instance with a two-profile config and TILILIX_DEBUG set
(the shared session instance has no profiles and no debug action).
"""

import time

import pytest

from helpers.actions import KEYBINDS
from helpers.app import TililixApp
from helpers.atspi import AtSpiHelper

CONFIG = """\
default_profile = "default"

[profiles.default]
color_scheme = "aci"

[profiles.work]
color_scheme = "aci"
"""


@pytest.fixture(autouse=True)
def reset_state():
    """No-op override — these tests own their app instance."""
    yield


@pytest.fixture
def profile_app(tmp_path):
    """A Tililix with two profiles under a private XDG_CONFIG_HOME."""
    config_dir = tmp_path / "tililix"
    config_dir.mkdir()
    (config_dir / "config.toml").write_text(CONFIG)
    app = TililixApp()
    app.extra_env = {"XDG_CONFIG_HOME": str(tmp_path), "TILILIX_DEBUG": "1"}
    app.start()
    atspi = AtSpiHelper(app_name="tililix", pid=app.process.pid)
    atspi.wait_for(lambda: atspi.find_app() is not None, timeout=10.0, msg="app in AT-SPI")
    time.sleep(0.5)
    yield app, atspi, config_dir / "config.toml"
    if app.is_running:
        app.stop()


def _leaf_profiles(workspace_json):
    """Every leaf's `profile` value found anywhere in the dumped workspace."""
    found = []

    def walk(node):
        if isinstance(node, dict):
            if "id" in node and "profile" in node:
                found.append(node["profile"])
            for v in node.values():
                walk(v)
        elif isinstance(node, list):
            for v in node:
                walk(v)

    walk(workspace_json)
    return found


def _wait_for_settled_tab_count(atspi, expected):
    """Wait for `expected` tabs, then confirm the count holds.

    A hold that also registered as a click would open a third tab a moment
    later, so a single `wait_for` on the count can pass transiently.
    """
    atspi.wait_for(
        lambda: atspi.count_by_role("page_tab") == expected,
        msg=f"{expected} tabs",
    )
    time.sleep(0.5)
    assert atspi.count_by_role("page_tab") == expected, (
        f"tab count must settle at {expected}"
    )


def test_hold_opens_picker_and_profile_lands_in_model(profile_app):
    """Holding '+' opens the picker; choosing 'work' creates a pane with that profile."""
    app, atspi, _ = profile_app
    plus = atspi.find_button("New Session")
    assert plus is not None
    x, y = atspi.screen_center(plus)
    app.hold_button(x, y)
    atspi.wait_for(lambda: atspi.find_by_name("work") is not None, msg="picker row 'work'")
    atspi.click_node(atspi.find_by_name("work"))
    _wait_for_settled_tab_count(atspi, 2)
    atspi.wait_for(
        lambda: "work" in _leaf_profiles(app.dump_workspace()),
        timeout=3.0,
        msg="a leaf with profile 'work' in the model",
    )


def test_short_click_still_creates_a_session(profile_app):
    """A plain click on '+' is a click, not a hold: no picker, one new tab."""
    app, atspi, _ = profile_app
    plus = atspi.find_button("New Session")
    atspi.click_node(plus)
    _wait_for_settled_tab_count(atspi, 2)
    assert atspi.find_by_name("work") is None, "no picker for a short click"


def test_profiles_crud_create_and_delete_round_trip(profile_app):
    """win.profiles opens the settings; New then Delete persist to disk."""
    app, atspi, config_path = profile_app
    app.activate_action("win.profiles")
    atspi.wait_for(lambda: atspi.find_button("+ New") is not None, msg="settings view")
    atspi.do_action(atspi.find_button("+ New"))
    atspi.wait_for(lambda: atspi.find_by_name("profile-1") is not None, msg="new row")
    atspi.wait_for(
        lambda: "[profiles.profile-1]" in config_path.read_text(),
        timeout=3.0,
        msg="profile-1 written back",
    )
    atspi.click_node(atspi.find_by_name("profile-1"))
    atspi.wait_for(lambda: atspi.find_button("Delete") is not None)
    atspi.do_action(atspi.find_button("Delete"))
    atspi.wait_for(lambda: atspi.find_by_name("profile-1") is None, msg="row removed")
    atspi.wait_for(
        lambda: "[profiles.profile-1]" not in config_path.read_text(),
        timeout=3.0,
        msg="profile-1 removed from disk",
    )


def _session_contexts(workspace_json):
    """Every session's `context` value in the dumped workspace, by session id."""
    return {
        sid: session.get("context")
        for sid, session in workspace_json["sessions"].items()
    }


def _leaf_contexts(workspace_json):
    """Every leaf's `context` value found anywhere in the dumped workspace."""
    found = []

    def walk(node):
        if isinstance(node, dict):
            if "id" in node and "profile" in node:
                found.append(node.get("context"))
            for v in node.values():
                walk(v)
        elif isinstance(node, list):
            for v in node:
                walk(v)

    walk(workspace_json)
    return found


def _showing_menu_items(atspi):
    """Menu items currently showing, in tree order (which is visual order)."""
    atspi._app = None
    return [i for i in atspi.find_all_by_role("menu_item") if atspi.is_showing(i)]


def _pick_dot_in_picker(app, atspi, name="Rose"):
    """Click the named context dot inside an open picker popover."""
    atspi.wait_for(lambda: atspi.find_button(name) is not None, msg=f"'{name}' dot")
    atspi.do_action(atspi.find_button(name))
    time.sleep(0.5)


def test_creation_picker_colours_the_session_not_the_pane(profile_app):
    """A new tab created from the picker with a dot is a session-scope context."""
    app, atspi, _ = profile_app
    before = _session_contexts(app.dump_workspace())
    assert all(c is None for c in before.values()), "no context at rest"

    plus = atspi.find_button("New Session")
    x, y = atspi.screen_center(plus)
    app.hold_button(x, y)
    _pick_dot_in_picker(app, atspi)
    atspi.wait_for(lambda: atspi.find_by_name("work") is not None, msg="picker row 'work'")
    atspi.click_node(atspi.find_by_name("work"))
    _wait_for_settled_tab_count(atspi, 2)

    def new_session_is_tagged():
        contexts = _session_contexts(app.dump_workspace())
        new_ids = set(contexts) - set(before)
        return len(new_ids) == 1 and contexts[new_ids.pop()] is not None

    atspi.wait_for(
        new_session_is_tagged,
        timeout=3.0,
        msg="the new tab's session carries the picked context",
    )
    assert all(c is None for c in _leaf_contexts(app.dump_workspace())), (
        "a new tab is a new session: nothing is tagged at pane scope"
    )


def test_split_from_the_picker_colours_the_new_pane(profile_app):
    """A split created from the picker with a dot stays pane-scope."""
    app, atspi, _ = profile_app
    split = atspi.find_button("Split Horizontally")
    x, y = atspi.screen_center(split)
    app.hold_button(x, y)
    _pick_dot_in_picker(app, atspi)
    atspi.wait_for(lambda: atspi.find_by_name("work") is not None, msg="picker row 'work'")
    atspi.click_node(atspi.find_by_name("work"))
    atspi.wait_for(lambda: len(atspi.terminal_panes()) == 2, msg="the split pane")

    atspi.wait_for(
        lambda: len([c for c in _leaf_contexts(app.dump_workspace()) if c is not None]) == 1,
        timeout=3.0,
        msg="exactly the new leaf carries the picked context",
    )
    assert all(
        c is None for c in _session_contexts(app.dump_workspace()).values()
    ), "a split never colours the whole session"


@pytest.mark.xfail(
    strict=True,
    reason=(
        "The popover's model menu items never fire their action: a click, an "
        "AT-SPI click, Return and space are all inert on Copy / Split Right / "
        "Close Pane / a Profile radio, while in the same popover the custom "
        "dot widget responds to a click and the Profile item still opens its "
        "submenu. Verify by hand; the day it works this test must be unmarked."
    ),
)
def test_profile_submenu_switches_only_the_clicked_pane(profile_app):
    """The terminal popover's Profile radio retags exactly one pane.

    The items carry no accessible name under GTK4, so they are addressed by
    position: the terminal popover holds six items — Copy, Paste, Split Right,
    Split Down, the Profile submenu, Close Pane — and the submenu page holds
    its own header plus one item per profile, sorted (`default`, `work`).
    """
    app, atspi, _ = profile_app
    app.send_keys(KEYBINDS["session.add-right"])
    atspi.wait_for(lambda: len(atspi.terminal_panes()) == 2, msg="a second pane")
    assert _leaf_profiles(app.dump_workspace()) == [], "no pane carries a profile yet"

    target = atspi.focused_terminal_pane() or atspi.showing_terminal_panes()[0]
    atspi.click_node(target, button=3)
    atspi.wait_for(lambda: len(_showing_menu_items(atspi)) == 6, msg="the terminal menu")
    atspi.do_action(_showing_menu_items(atspi)[4])
    atspi.wait_for(lambda: len(_showing_menu_items(atspi)) == 3, msg="the Profile submenu")
    atspi.click_node(_showing_menu_items(atspi)[2])
    app.send_keys("Escape")

    atspi.wait_for(
        lambda: _leaf_profiles(app.dump_workspace()) == ["work"],
        timeout=3.0,
        msg="exactly one of the two panes switched to 'work'",
    )


def test_renaming_a_profile_retags_the_panes_that_used_it(profile_app):
    """A rename in the CRUD editor follows through to every leaf on that name."""
    app, atspi, _ = profile_app
    # Give a pane the 'work' profile through the creation picker.
    plus = atspi.find_button("New Session")
    x, y = atspi.screen_center(plus)
    app.hold_button(x, y)
    atspi.wait_for(lambda: atspi.find_by_name("work") is not None, msg="picker row 'work'")
    atspi.click_node(atspi.find_by_name("work"))
    _wait_for_settled_tab_count(atspi, 2)
    atspi.wait_for(
        lambda: "work" in _leaf_profiles(app.dump_workspace()),
        timeout=3.0,
        msg="a leaf on 'work'",
    )

    app.activate_action("win.profiles")
    atspi.wait_for(lambda: atspi.find_by_name("work") is not None, msg="the 'work' row")
    atspi.click_node(atspi.find_by_name("work"))
    atspi.wait_for(lambda: atspi.find_button("Delete") is not None, msg="editor open")
    entries = [e for e in atspi.find_all_by_role("text") if atspi.is_showing(e)]
    assert entries, "the editor's Name entry"
    atspi.click_node(entries[0])
    app.send_keys("ctrl+a")
    app.type_text("nightshift")
    app.send_keys("Return")

    atspi.wait_for(
        lambda: "nightshift" in _leaf_profiles(app.dump_workspace())
        and "work" not in _leaf_profiles(app.dump_workspace()),
        timeout=3.0,
        msg="the pane follows the renamed profile",
    )
