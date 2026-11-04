"""The suite refuses to run, and the app to start, without the wrapper's display opt-in."""

import os
import subprocess
import sys
from pathlib import Path

import pytest

from helpers.app import TililixApp

UI_DIR = Path(__file__).resolve().parent


def _without_opt_in():
    """This environment minus TILILIX_TEST_DISPLAY."""
    return {k: v for k, v in os.environ.items() if k != "TILILIX_TEST_DISPLAY"}


@pytest.mark.parametrize("value", [None, "0", "yes", " 1"])
def test_a_bare_pytest_run_stops_before_collecting_anything(value):
    env = _without_opt_in() | ({"TILILIX_TEST_DISPLAY": value} if value is not None else {})
    done = subprocess.run([sys.executable, "-m", "pytest", "-p", "no:cacheprovider", "--collect-only", "-q",
                           "test_harness.py"], cwd=UI_DIR, env=env, capture_output=True, text=True, timeout=120)
    output = done.stdout + done.stderr
    assert done.returncode != 0, output
    assert "scripts/ui-test.sh" in output and "test_harness" not in done.stdout


def test_the_app_refuses_to_start_without_the_opt_in(monkeypatch):
    monkeypatch.delenv("TILILIX_TEST_DISPLAY", raising=False)
    app = TililixApp(binary="/nonexistent/tililix")
    with pytest.raises(RuntimeError, match="scripts/ui-test.sh"):
        app.start()
    assert app.process is None
