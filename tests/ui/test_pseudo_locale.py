"""Pseudo-locale sweep: no untranslated Tililix text on the main surfaces.

The instance runs with LANGUAGE=en@pseudo. That catalogue (from
scripts/i18n/pseudo.py) wraps every msgstr in ⟦…⟧, so an accessible name or
description without the mark is text the GUI never looked up. The exceptions
are the strings listed in pseudo_allow.txt (user data, GTK's own strings).
Run pseudo.py after the last release build.
"""

from pathlib import Path

import pytest

from helpers.app import TililixApp
from helpers.atspi import AtSpiHelper
from helpers.locale import active_catalogue, generated_locale, locale_env, msgstrs
from helpers.prefs import click_when_showing

ALLOW = Path(__file__).with_name("pseudo_allow.txt")
MARK = "⟦"
# An empty config lists no profile in Preferences; the sweep opens this one's
# editor. /bin/sh sets no window title, so no shell prompt's title reaches the sweep; the
# tab and window then show the title derived from the process (see terminal_titles).
CONFIG = 'default_profile = "default"\n\n[profiles.default]\ncolor_scheme = "aci"\nshell = "/bin/sh"\n'


@pytest.fixture(autouse=True)
def reset_state():
    """Replaces conftest's reset: this module drives only its own instance."""
    yield


def load_allowlist(path=ALLOW):
    """Exact text → reason, from `text<TAB>reason` lines; `#` starts a comment line."""
    allowed = {}
    for number, line in enumerate(path.read_text(encoding="utf-8").splitlines(), 1):
        if not line.strip() or line.startswith("#"):
            continue
        text, tab, reason = line.partition("\t")
        assert tab and text and reason.strip(), f"{path.name}:{number}: expected 'text<TAB>reason'"
        allowed[text] = reason.strip()
    return allowed


@pytest.fixture(scope="module")
def catalogue():
    """The en@pseudo catalogue that the binary loads."""
    return active_catalogue("en@pseudo")


@pytest.fixture(scope="module")
def pseudo(tmp_path_factory):
    """A Tililix instance under the pseudo-locale, with one profile, and its AT-SPI helper."""
    config_home = tmp_path_factory.mktemp("xdg-pseudo")
    (config_home / "tililix").mkdir()
    (config_home / "tililix" / "config.toml").write_text(CONFIG, encoding="utf-8")
    app = TililixApp()
    app.extra_env = {
        "XDG_CONFIG_HOME": str(config_home),
        **locale_env("en@pseudo", generated_locale()),
    }
    app.start()
    atspi = AtSpiHelper(app_name="tililix", pid=app.process.pid)
    atspi.wait_for(lambda: atspi.find_app() is not None, timeout=5.0, msg="Tililix in the AT-SPI tree")
    yield app, atspi
    app.stop()


def _nodes(atspi):
    """Every node below the application root (the root's own name is the program name)."""
    atspi._app = None
    root = atspi.find_app()
    stack = [] if root is None else [root.get_child_at_index(i) for i in range(root.get_child_count())]
    while stack:
        node = stack.pop()
        if node is None:
            continue
        try:
            yield node
            stack.extend(node.get_child_at_index(i) for i in range(node.get_child_count()))
        except Exception:
            continue


def terminal_titles():
    """Titles the terminal content gives a pane, not UI strings: the idle shell's directory
    (the instance starts in this process's cwd; home shown as ~) and the shell's name."""
    cwd, home = Path.cwd(), Path.home()
    shown = "~" if cwd == home else f"~/{cwd.relative_to(home)}" if cwd.is_relative_to(home) else str(cwd)
    return {str(cwd), shown, "sh"}


def untranslated(atspi, allowed):
    """{text: role} for names/descriptions with ≥ 2 letters, no ⟦ mark, not allowlisted,
    and not a title that comes from the terminal (see terminal_titles)."""
    allowed = allowed.keys() | terminal_titles()
    found = {}
    for node in _nodes(atspi):
        try:
            texts = (node.get_name() or "", node.get_description() or "")
            role = node.get_role_name()
        except Exception:
            continue
        for text in texts:
            if MARK in text or text in allowed or sum(c.isalpha() for c in text) < 2:
                continue
            found.setdefault(text, role)
    return found


def find_showing(atspi, wanted):
    """First showing node whose name or description is in `wanted`, or None."""
    for node in _nodes(atspi):
        try:
            if (node.get_name() in wanted or node.get_description() in wanted) and atspi.is_showing(node):
                return node
        except Exception:
            continue
    return None


def showing_role(atspi, role, wanted):
    """First showing node of `role` whose name is in `wanted`, or None."""
    atspi._app = None
    for node in atspi.find_all_by_role(role):
        if (node.get_name() or "") in wanted and atspi.is_showing(node):
            return node
    return None


def showing_menu_items(atspi):
    """Menu items currently showing."""
    atspi._app = None
    return [i for i in atspi.find_all_by_role("menu_item") if atspi.is_showing(i)]


def test_main_surfaces_are_translated(pseudo, catalogue):
    app, atspi = pseudo
    allowed = load_allowlist()
    offenders = {}

    def sweep(surface):
        for text, role in untranslated(atspi, allowed).items():
            offenders.setdefault(text, f"{surface} ({role})")

    sweep("main window")

    menu_button = msgstrs(catalogue, "Main Menu")
    click_when_showing(atspi, lambda: find_showing(atspi, menu_button), msg="the main menu button",
                       click=atspi.click_node)
    atspi.wait_for(lambda: showing_menu_items(atspi), msg="the main menu")
    sweep("main menu")
    app.focus_window()
    app.send_keys("Escape")
    atspi.wait_for(lambda: not showing_menu_items(atspi), msg="the main menu closed")

    frame = next(f for f in atspi.find_all_by_role("frame") if atspi.is_showing(f))
    atspi.click_node(frame, button=3)  # the window's centre is terminal
    atspi.wait_for(lambda: showing_menu_items(atspi), msg="the terminal menu")
    sweep("terminal menu")
    app.focus_window()
    app.send_keys("Escape")
    atspi.wait_for(lambda: not showing_menu_items(atspi), msg="the terminal menu closed")

    app.activate_action("app.preferences")
    general, profiles = msgstrs(catalogue, "General"), msgstrs(catalogue, "Profiles")
    atspi.wait_for(lambda: showing_role(atspi, "page_tab", general) is not None, timeout=5.0,
                   msg="Preferences")
    sweep("Preferences › Profiles")
    click_when_showing(atspi, lambda: showing_role(atspi, "page_tab", general), msg="the General page tab")
    atspi.wait_for(lambda: find_showing(atspi, msgstrs(catalogue, "Notifications")) is not None,
                   msg="the General page")
    sweep("Preferences › General")
    click_when_showing(atspi, lambda: showing_role(atspi, "page_tab", profiles), msg="the Profiles page tab")
    click_when_showing(atspi, lambda: showing_role(atspi, "list_item", {"default"}), msg="the profile list",
                       click=atspi.click_node)
    atspi.wait_for(lambda: find_showing(atspi, msgstrs(catalogue, "Command")) is not None,
                   msg="the profile editor")
    sweep("Preferences › profile editor")
    app.focus_window()
    app.send_keys("Escape")

    app.activate_action("app.shortcuts")
    atspi.wait_for(lambda: find_showing(atspi, msgstrs(catalogue, "Keyboard Shortcuts")) is not None,
                   timeout=5.0, msg="the shortcuts dialog")
    sweep("Keyboard Shortcuts")

    assert not offenders, "untranslated under en@pseudo:\n" + "\n".join(
        f"  {text!r}: {where}" for text, where in sorted(offenders.items())
    )
