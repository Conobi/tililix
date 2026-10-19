"""check.py runs every check, catalogue checks first, in a fixed order."""

import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

import check  # noqa: E402  (scripts/i18n/check.py)
from i18nlib import catalog_checks  # noqa: E402


def test_all_runs_every_check_in_order():
    assert list(check.CHECKS) == ["pot", "merged", "notes", "msgfmt", "unmarked", "markup", "env", "errors"]


def test_catalogue_checks_are_the_library_functions():
    assert check.CHECKS["pot"] is catalog_checks.check_pot
    assert check.CHECKS["merged"] is catalog_checks.check_merged
    assert check.CHECKS["msgfmt"] is catalog_checks.check_msgfmt
