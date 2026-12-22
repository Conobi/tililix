"""release-gate.py: exit codes, and every problem reported at once."""

import importlib.util
from pathlib import Path

import pytest

from i18nlib.weblate import WeblateError

_spec = importlib.util.spec_from_file_location("release_gate", Path(__file__).resolve().parents[1] / "release-gate.py")
gate = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(gate)
URL = "https://github.com/Conobi/tililix/pull/9"


def _unreachable():
    raise WeblateError("gh: TimeoutExpired")


@pytest.fixture
def checks(monkeypatch):
    """The gate's checks replaced by the findings a test puts in the dict."""
    monkeypatch.delenv("GITHUB_ACTIONS", raising=False)
    found = {}

    def result(name):
        value = found.get(name, [])
        if isinstance(value, Exception):
            raise value
        return value
    monkeypatch.setattr(gate, "FIXES", {n: (lambda root, n=n: result(n), fix) for n, (_, fix) in gate.FIXES.items()})
    return found


def test_clear(checks, capsys):
    assert gate.main([], find=lambda: None) == 0
    assert "ready to release" in capsys.readouterr().out


def test_every_problem_is_reported_with_its_fix(checks, capsys):
    checks.update(pot=["stale"], complete=[f"po/fr.po: untranslated: {i}" for i in range(12)])
    assert gate.main([], find=lambda: URL) == 1
    out = capsys.readouterr().out
    assert URL in out and "update-pot.py" in out and "translate.py" in out and "2 more" in out


def test_an_unreachable_github_or_a_broken_check_fails_closed(checks):
    assert gate.main([], find=_unreachable) == 2
    checks["safety"] = ValueError("bad toml")
    assert gate.main([], find=lambda: None) == 2


def test_warn_never_blocks(checks, capsys):
    checks.update(pot=["stale"], safety=OSError("gone"))
    assert gate.main(["--warn"], find=_unreachable) == 0
    assert "stale" in capsys.readouterr().out


def test_a_translation_cannot_inject_a_workflow_command(checks, capsys, monkeypatch):
    monkeypatch.setenv("GITHUB_ACTIONS", "true")
    checks["safety"] = ["x\n::set-output name=a::b", "100%"]
    assert gate.main([], find=lambda: None) == 1
    lines = capsys.readouterr().out.splitlines()
    assert len(lines) == 1 and lines[0].startswith("::error title=Translations::") and "100%25" in lines[0]
