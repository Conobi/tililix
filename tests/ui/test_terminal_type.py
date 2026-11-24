"""TERM seen by a pane's child: xterm-256color without the entry, xterm-tililix-256color once it is found.

Own instance under a private XDG_CONFIG_HOME and a private TERMINFO directory the
test fills while the app runs: a pane opened afterwards must see the change.
"""

import shlex
import time

import pytest

from helpers.app import TililixApp, default_config_home
from helpers.atspi import AtSpiHelper


@pytest.fixture(autouse=True)
def reset_state():
    """No-op override: this test owns its app instance."""
    yield


@pytest.fixture
def term_app(tmp_path):
    """A Tililix whose TERMINFO is an empty private directory (so the entry is absent)."""
    terminfo = tmp_path / "terminfo"
    terminfo.mkdir()
    app = TililixApp()
    app.extra_env = {
        "XDG_CONFIG_HOME": default_config_home(tmp_path / "xdg"),
        "TILILIX_DEBUG": "1",
        "TERMINFO": str(terminfo),
        "TERMINFO_DIRS": str(terminfo),
        "HOME": str(tmp_path),
    }
    app.start()
    atspi = AtSpiHelper(app_name="tililix", pid=app.process.pid)
    atspi.wait_for(lambda: atspi.find_app() is not None, timeout=10.0, msg="app in AT-SPI")
    atspi.wait_for(lambda: atspi.focused_terminal_pane() is not None,
                   timeout=10.0, msg="the window mapped with a focused terminal")
    yield app, terminfo
    if app.is_running:
        app.stop()


def _term_of_new_tab(app, out):
    """Opens a tab that writes its $TERM to `out`; returns the text once written."""
    script = f"echo \"$TERM\" > {shlex.quote(str(out))}; exec sleep 30"
    result = app.cli("tab", "--pane", "focused", "-e", "sh", "-c", script)
    assert result.returncode == 0, result.stderr
    deadline = time.monotonic() + 10.0
    while time.monotonic() < deadline:
        if out.exists() and out.read_text().endswith("\n"):
            return out.read_text().strip()
        time.sleep(0.1)
    raise AssertionError("the child never wrote its TERM")


def test_term_follows_the_installed_entry_at_each_spawn(term_app, tmp_path):
    app, terminfo = term_app
    assert _term_of_new_tab(app, tmp_path / "before") == "xterm-256color"
    (terminfo / "x").mkdir()
    (terminfo / "x" / "xterm-tililix-256color").write_bytes(b"placeholder: only its presence is probed")
    assert _term_of_new_tab(app, tmp_path / "after") == "xterm-tililix-256color"
