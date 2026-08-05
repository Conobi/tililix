"""Key repeat regression tests — run with a dedicated app instance.

This module overrides the session-scoped reset_state fixture from conftest
to avoid spawning a second Tililix instance. Under Xvfb without a window
manager, xdotool key --window does not deliver events to GTK4's key
controllers, so we rely on the single-window focus fallback instead.
"""

import time

import pytest

from helpers.app import TililixApp


@pytest.fixture(autouse=True)
def reset_state():
    """No-op override — key repeat tests use their own app instance."""
    yield


@pytest.fixture
def repeat_app(tmp_path):
    """Launch a fresh Tililix with PTY write logging enabled."""
    log_file = tmp_path / "pty.log"
    app = TililixApp()
    app.extra_env = {"TILILIX_PTY_LOG": str(log_file)}
    app.start()
    # Clear window_id so send_keys uses the global fallback (no --window).
    # GTK4 under Xvfb ignores synthetic key events sent via --window;
    # the global path works because this is the only window on the display.
    app.window_id = None
    # Wait for the shell prompt to settle before testing.
    time.sleep(1.0)
    yield app, log_file
    if app.is_running:
        app.stop()


def test_single_keypress_no_runaway_repeat(repeat_app):
    """A single keypress must not trigger runaway fallback repeat.

    The fallback repeat timer has a 500ms delay. If the key release
    fails to cancel it, extra bytes appear in the PTY log after the
    delay. We wait 800ms — well past the trigger point — and assert
    only one byte was written.
    """
    app, log_file = repeat_app
    # Truncate the log to ignore any startup shell output.
    log_file.write_bytes(b"")

    app.send_keys("a", delay=0.0)
    # Wait past the 500ms fallback delay + one 33ms tick.
    time.sleep(0.8)

    logged = log_file.read_bytes()
    assert len(logged) == 1, (
        f"Expected 1 byte from single keypress, got {len(logged)}: {logged!r}. "
        f"Fallback repeat timer likely fired after key release."
    )
    assert logged == b"a", f"Expected b'a', got {logged!r}"
