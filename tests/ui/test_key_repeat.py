"""Key repeat regression tests — run with a dedicated app instance.

This module overrides the session-scoped reset_state fixture from conftest
and starts its own Tililix, whose only profile runs a recorder instead of a
shell: the recorder puts its terminal in raw mode and copies every byte the
app writes to the PTY into a file. That observes the PTY stream in a release
build, where the app's own TILILIX_PTY_LOG writer is compiled out.
"""

import time

import pytest

from helpers.app import TililixApp
from helpers.atspi import AtSpiHelper

# The fallback repeat timer fires 500 ms after a press, then every 33 ms.
FALLBACK_REPEAT_DELAY = 0.5
# How long a single keypress must stay a single byte: past the delay plus
# several ticks, so a timer that survived the release has written by then.
OBSERVATION_WINDOW = FALLBACK_REPEAT_DELAY + 0.3

RECORDER = """\
#!/bin/sh
stty raw -echo
exec cat > "{out}"
"""


@pytest.fixture(autouse=True)
def reset_state():
    """No-op override — key repeat tests use their own app instance."""
    yield


@pytest.fixture
def repeat_app(tmp_path):
    """A Tililix whose pane runs the raw-mode recorder; yields (app, atspi, record path).

    Ready once the recorder has created its file: by then `stty` has run, so
    every later byte reaches the file unaltered and unbuffered.
    """
    record = tmp_path / "pty.bytes"
    recorder = tmp_path / "recorder.sh"
    recorder.write_text(RECORDER.format(out=record))
    recorder.chmod(0o700)
    config_dir = tmp_path / "tililix"
    config_dir.mkdir()
    (config_dir / "config.toml").write_text(
        f'default_profile = "rec"\n\n[profiles.rec]\nshell = "{recorder}"\n'
    )
    app = TililixApp()
    app.extra_env = {"XDG_CONFIG_HOME": str(tmp_path)}
    app.start()
    atspi = AtSpiHelper(app_name="tililix", pid=app.process.pid)
    atspi.wait_for(lambda: atspi.focused_terminal_pane() is not None,
                   timeout=10.0, msg="the terminal to take keyboard focus")
    atspi.wait_for(record.exists, timeout=10.0, msg="the recorder to start")
    yield app, atspi, record
    if app.is_running:
        app.stop()


def test_single_keypress_no_runaway_repeat(repeat_app):
    """A single keypress must not trigger runaway fallback repeat.

    If the key release fails to cancel the fallback timer, extra bytes
    reach the PTY once its delay has passed. The byte is first awaited,
    then the recording must stay unchanged through the observation window:
    proving that nothing more arrives needs that window to elapse.
    """
    app, atspi, record = repeat_app

    app.send_keys("a", delay=0.0)
    atspi.wait_for(lambda: record.read_bytes() != b"", msg="the keypress byte")
    time.sleep(OBSERVATION_WINDOW)

    logged = record.read_bytes()
    assert logged == b"a", (
        f"Expected b'a' from a single keypress, got {logged!r}. "
        f"Fallback repeat timer likely fired after key release."
    )
