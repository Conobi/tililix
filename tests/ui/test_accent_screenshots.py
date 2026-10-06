"""Screenshots of the window accent on three colour schemes, for a person to judge.

Skipped unless TILILIX_SHOT_DIR names a directory. Nothing here asserts on
colours (the Rust tests do): it drives a private instance into each state the
accent shows in and captures the display. Run it through scripts/ui-test.sh,
which provides the private Xvfb and buses:

    TILILIX_SHOT_DIR=/tmp/tililix-accent-shots scripts/ui-test.sh test_accent_screenshots.py
"""

import os
import pathlib
import subprocess
import time

import gi
import pytest

gi.require_version("Atspi", "2.0")
from gi.repository import Atspi  # noqa: E402

from helpers.app import TililixApp  # noqa: E402
from helpers.atspi import AtSpiHelper  # noqa: E402

SHOT_DIR = os.environ.get("TILILIX_SHOT_DIR")

# Drives the pointer and grabs the root window, so it must only ever run on
# the private display scripts/ui-test.sh creates (it alone exports
# TILILIX_TEST_DISPLAY), never on the developer's session.
pytestmark = pytest.mark.skipif(
    not SHOT_DIR or os.environ.get("TILILIX_TEST_DISPLAY") != "1",
    reason="set TILILIX_SHOT_DIR and run through scripts/ui-test.sh to capture accent screenshots",
)

CONFIG = """\
default_profile = "shot"

[profiles.shot]
color_scheme = "{scheme}"
cursor_style = "block"
shell = "/bin/sh"

[notifications]
accent_color = "{accent}"
"""

# Puts the prompt on the middle row, so a drag through the pane's centre
# selects the cursor's cell.
CENTER_PROMPT = (
    'clear; n=$(( $(tput lines) / 2 )); '
    'while [ "$n" -gt 1 ]; do echo; n=$((n - 1)); done'
)
# Rings once the focus has moved back to the other pane.
BELL_LATER = "sleep 3; printf '\\a'; exec sh"
# Rings once a new tab has hidden this one.
BELL_BEHIND = "sleep 2; printf '\\a'"


@pytest.fixture(autouse=True)
def reset_state():
    """No-op override: every case starts an instance of its own."""
    yield


def _shot(name):
    """Captures the whole private display to `<TILILIX_SHOT_DIR>/<name>.png`."""
    path = pathlib.Path(SHOT_DIR) / f"{name}.png"
    path.parent.mkdir(parents=True, exist_ok=True)
    subprocess.run(["import", "-window", "root", str(path)], check=True, timeout=10)
    return path


def _showing(atspi, role, name):
    """The first SHOWING node of `role` named `name`, or None."""
    for node in atspi.find_all_by_role(role):
        if (node.get_name() or "") == name and atspi.is_showing(node):
            return node
    return None


def _xdotool(*args):
    subprocess.run(["xdotool", *map(str, args)], check=True, timeout=5)
    time.sleep(0.1)


def _cursor_on(app):
    """Restarts the focused pane's cursor blink in its visible phase.

    Moves the focus right and back: the terminal's focus-in restarts the
    750 ms blink timer visible and redraws. A key cannot do it: any but a
    modifier clears the selection, and a modifier marks the cursor visible
    without redrawing, so the frame keeps a hidden cursor.
    """
    assert app.cli("focus", "right", "--pane", "focused").returncode == 0
    assert app.cli("focus", "left", "--pane", "focused").returncode == 0
    time.sleep(0.15)


def _scroll_into_view(atspi, label, below):
    """Wheels the pointer's scrollable down a notch at a time until `label`'s
    node sits wholly above the node `below` (both WINDOW extents)."""
    limit = below.get_extents(Atspi.CoordType.WINDOW).y - 8
    for _ in range(30):
        rect = _showing(atspi, "label", label).get_extents(Atspi.CoordType.WINDOW)
        if 0 < rect.y + rect.height < limit:
            return
        _xdotool("click", 5)
        time.sleep(0.05)
    raise AssertionError(f"{label!r} never scrolled into view")


def _select_through_the_cursor(atspi, pane):
    """Drags from the pane's left edge three rows above its centre to three
    rows below it, so the whole middle row, the cursor's, is selected."""
    rect = pane.get_extents(Atspi.CoordType.WINDOW)
    cx, cy = atspi.screen_center(pane)
    _xdotool("mousemove", cx - rect.width // 2 + 6, cy - 60)
    _xdotool("mousedown", 1)
    _xdotool("mousemove", cx, cy)
    _xdotool("mousemove", cx + rect.width // 4, cy + 60)
    _xdotool("mouseup", 1)


@pytest.mark.parametrize(
    "scheme, accent",
    [
        ("dracula", "auto"),
        ("catppuccin-latte", "auto"),
        ("synthwave-84", "auto"),
        ("dracula", "system"),
    ],
)
def test_capture_accent_surfaces(tmp_path, scheme, accent):
    """Header tint, selection, overview dot, a switch and Apply, per scheme."""
    config_dir = tmp_path / "tililix"
    config_dir.mkdir()
    (config_dir / "config.toml").write_text(CONFIG.format(scheme=scheme, accent=accent))
    app = TililixApp()
    app.extra_env = {"XDG_CONFIG_HOME": str(tmp_path)}
    app.start()
    try:
        atspi = AtSpiHelper(app_name="tililix", pid=app.process.pid)
        atspi.wait_for(lambda: atspi.focused_terminal_pane() is not None,
                       timeout=10.0, msg="the window mapped with a focused terminal")
        prefix = f"{scheme}-{accent}"

        # 1. A bell in the unfocused right pane tints its header.
        assert app.cli("split", "right", "--pane", "focused", "--", "sh", "-c", BELL_LATER).returncode == 0
        atspi.wait_for(lambda: len(atspi.terminal_panes()) == 2, msg="the split")
        assert app.cli("focus", "left", "--pane", "focused").returncode == 0
        time.sleep(4.0)
        atspi.park_pointer()
        _shot(f"{prefix}-1-header-tint")

        # 2. A selection with the block cursor inside it, in two frames; each
        # restarts the blink visible first.
        app.run_shell_line(CENTER_PROMPT)
        app.type_text("echo accent selection")
        _select_through_the_cursor(atspi, atspi.focused_terminal_pane())
        atspi.park_pointer()
        _cursor_on(app)
        _shot(f"{prefix}-2-selection-a")
        time.sleep(0.5)
        _cursor_on(app)
        _shot(f"{prefix}-2-selection-b")

        # 3. A bell in the first tab once a new one hides it: the overview
        # marks that tab's thumbnail.
        app.send_keys("ctrl+c")
        app.run_shell_line(BELL_BEHIND)
        assert app.cli("tab", "--pane", "focused").returncode == 0
        time.sleep(3.0)
        app.activate_action("win.toggle-overview")
        time.sleep(1.5)
        _shot(f"{prefix}-3-overview-dot")
        app.activate_action("win.toggle-overview")
        time.sleep(0.8)

        # 4. Preferences, General page: its sliders and the Inner Border switch.
        app.activate_action("app.preferences")
        atspi.wait_for(lambda: _showing(atspi, "page_tab", "General") is not None,
                       timeout=5.0, msg="the preferences dialog")
        general = _showing(atspi, "page_tab", "General")
        atspi.do_action(general)
        time.sleep(0.8)
        atspi.hover_node(_showing(atspi, "label", "Text Transparency"))
        _scroll_into_view(atspi, "Inner Border", general)
        atspi.park_pointer()
        _shot(f"{prefix}-4-prefs-switch")

        # 5. A new profile's editor, whose Apply is enabled.
        atspi.do_action(_showing(atspi, "page_tab", "Profiles"))
        atspi.wait_for(lambda: _showing(atspi, "button", "Add Profile") is not None,
                       msg="the profile list")
        atspi.do_action(_showing(atspi, "button", "Add Profile"))
        atspi.wait_for(lambda: _showing(atspi, "button", "Apply") is not None,
                       msg="the new profile's editor")
        time.sleep(0.8)
        _shot(f"{prefix}-5-prefs-apply")
    finally:
        app.stop()
