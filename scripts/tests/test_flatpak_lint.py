"""flatpak-lint-check.py: errors always fail, only listed warnings pass."""

import importlib.util
import json
import sys
from pathlib import Path

import pytest

ROOT = Path(__file__).resolve().parents[2]
_spec = importlib.util.spec_from_file_location("flatpak_lint_check", ROOT / "scripts" / "flatpak-lint-check.py")
chk = importlib.util.module_from_spec(_spec)
sys.modules["flatpak_lint_check"] = chk
_spec.loader.exec_module(chk)

ALLOWED = {"finish-args-flatpak-spawn-access"}


def report(errors=(), warnings=()):
    return json.dumps({"errors": list(errors), "warnings": list(warnings), "info": ["x"]})


def test_a_clean_report_passes():
    assert chk.judge(report(), ALLOWED) == []


def test_the_expected_warning_passes():
    assert chk.judge(report(warnings=["finish-args-flatpak-spawn-access"]), ALLOWED) == []


def test_another_warning_fails():
    assert chk.judge(report(warnings=["appstream-summary-too-long"]), ALLOWED) == ["warning appstream-summary-too-long"]


def test_an_error_fails_even_when_listed():
    problems = chk.judge(report(errors=["finish-args-flatpak-spawn-access"]), ALLOWED)
    assert problems == ["error finish-args-flatpak-spawn-access"]


def test_a_report_without_errors_or_warnings_keys_is_clean():
    assert chk.judge(json.dumps({"message": "See https://docs.flathub.org/linter"}), ALLOWED) == []
    assert chk.judge(json.dumps({"warnings": ["finish-args-flatpak-spawn-access"], "info": ["x"]}), ALLOWED) == []


def test_an_unreadable_report_fails():
    with pytest.raises(chk.LintError):
        chk.judge("not json", ALLOWED)
    with pytest.raises(chk.LintError):
        chk.judge("{}", ALLOWED)
    with pytest.raises(chk.LintError):
        chk.judge("[]", ALLOWED)


def test_the_committed_allow_list_is_exactly_one_code():
    text = (ROOT / "packaging" / "flatpak" / "lint-expected.txt").read_text(encoding="utf-8")
    assert chk.load_allowed(text) == ALLOWED
