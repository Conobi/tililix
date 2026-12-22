#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.12"
# dependencies = ["polib"]
# ///
"""Refuse a release while translation work is unmerged or incomplete. Exit 0: clear; 1: work pending; 2: could not check.

Usage: release-gate.py [--warn]
  --warn  report the same problems, always exit 0
"""

import argparse
import os
import sys
from collections.abc import Callable
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))

from i18nlib import catalog_checks  # noqa: E402
from i18nlib.weblate import WeblateError, open_pull_request  # noqa: E402

ROOT = Path(__file__).resolve().parents[2]
SHOWN = 10
FIXES = {
    "pot": (catalog_checks.check_pot, "run scripts/i18n/update-pot.py and commit po/"),
    "merged": (catalog_checks.check_merged, "run scripts/i18n/update-pot.py and commit po/"),
    "complete": (catalog_checks.check_complete, "run scripts/i18n/translate.py --all and commit po/"),
    "msgfmt": (catalog_checks.check_msgfmt, "fix the listed translations"),
    "safety": (catalog_checks.check_safety, "fix the listed translations"),
}


def problems(root: Path, find: Callable[[], str | None] = open_pull_request) -> tuple[list[str], list[str]]:
    """(work pending, checks that could not run), every problem collected before anything is reported."""
    pending, broken = [], []
    try:
        if url := find():
            pending.append(f"Weblate's pull request is open: merge {url}")
    except WeblateError as err:
        broken.append(f"could not ask GitHub for Weblate's pull request: {err}")
    for name, (check, fix) in FIXES.items():
        try:
            findings = check(root)
        except (OSError, ValueError) as err:
            broken.append(f"{name}: {type(err).__name__}: {err}")
            continue
        if findings:
            more = [f"… and {len(findings) - SHOWN} more"] if len(findings) > SHOWN else []
            pending.append("\n  ".join([f"{name}: {fix}", *findings[:SHOWN], *more]))
    return pending, broken


def annotation(text: str, level: str) -> str:
    """`text` as a GitHub workflow command; translations are untrusted, so newlines and `%` are escaped."""
    escaped = text.replace("%", "%25").replace("\r", "%0D").replace("\n", "%0A")
    return f"::{level} title=Translations::{escaped}"


def main(argv: list[str] | None = None, *, root: Path = ROOT, find: Callable[[], str | None] = open_pull_request) -> int:
    """Print every problem and return the exit code; keyword arguments exist for tests."""
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--warn", action="store_true", help="report only, always exit 0")
    args = parser.parse_args(argv)
    pending, broken = problems(root, find)
    for text in [*pending, *broken]:
        in_actions = os.environ.get("GITHUB_ACTIONS") == "true"
        print(annotation(text, "warning" if args.warn else "error") if in_actions else text)
    if not pending and not broken:
        print("translations: ready to release")
    return 0 if args.warn else 2 if broken else 1 if pending else 0


if __name__ == "__main__":
    sys.exit(main())
