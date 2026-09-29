"""CLI scenarios: `tililix` run as a separate process against the test instance."""

import os
import subprocess


def _cli(app, *args, env_extra=None):
    """Run the tililix binary against the test instance and capture its output.

    `TILILIX_PANE` is dropped so a developer running the suite from inside a
    Tililix pane does not leak their pane into the scenario.
    """
    env = os.environ.copy()
    env["TILILIX_APP_ID"] = app.app_id
    env.pop("TILILIX_PANE", None)
    env.update(env_extra or {})
    return subprocess.run(
        [app.binary, *args], env=env, capture_output=True, text=True, timeout=10
    )


def _window_count(app):
    """Number of windows in the model."""
    return len(app.dump_workspace()["windows"])


def _shows_title(atspi, title):
    """Whether any window shows `title` (a lone tab has no tab bar, so this
    looks for the header's title label rather than a page tab)."""
    atspi._app = None
    return atspi.find_by_name(title) is not None


def test_bare_tililix_forwards_a_titled_window(app, atspi):
    """A second `tililix` hands its request to the running instance and exits 0 silently."""
    result = _cli(app, "--title", "cli-window", "-e", "sleep", "3")
    assert result.returncode == 0, result.stderr
    assert result.stdout == ""
    atspi.wait_for(lambda: _window_count(app) == 2, timeout=3.0, msg="the forwarded window")
    atspi.wait_for(lambda: _shows_title(atspi, "cli-window"), timeout=3.0, msg="its custom title")
    # `sleep 3` exits, closing the only pane and so the window.
    atspi.wait_for(lambda: _window_count(app) == 1, timeout=6.0, msg="the window to close with its program")


def test_an_unknown_program_fails_before_any_window(app):
    """`-e` is resolved before the model changes: exit 1, no window."""
    result = _cli(app, "-e", "tililix-no-such-command")
    assert result.returncode == 1
    assert "command not found: tililix-no-such-command" in result.stderr
    assert _window_count(app) == 1
