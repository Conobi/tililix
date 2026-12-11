#!/usr/bin/env python3
"""Judge one `flatpak-builder-lint` JSON report.

Usage: flatpak-lint-check.py --label NAME --expected FILE < report.json
Every error fails. A warning fails unless its code is in the expected file (one code
per line, `#` comments). Exit: 0 clean, 1 findings, 2 unreadable report.
"""

from __future__ import annotations

import argparse
import json
import sys
from pathlib import Path


class LintError(Exception):
    """The report is not a linter report."""


def load_allowed(text: str) -> set[str]:
    """Codes from an expected-warnings file."""
    return {line.strip() for line in text.splitlines() if line.strip() and not line.lstrip().startswith("#")}


def judge(report_text: str, allowed: set[str]) -> list[str]:
    """Findings that fail the run, as `error CODE` / `warning CODE` strings."""
    try:
        report = json.loads(report_text)
        # The linter leaves out `errors` and `warnings` when it has none of them.
        if not isinstance(report, dict) or not report.keys() & {"errors", "warnings", "info", "message"}:
            raise LintError(f"not a flatpak-builder-lint report: {report!r:.80}")
        errors, warnings = report.get("errors", []), report.get("warnings", [])
    except json.JSONDecodeError as exc:
        raise LintError(f"not a flatpak-builder-lint report: {exc!r}") from exc
    return [f"error {code}" for code in errors] + [f"warning {code}" for code in warnings if code not in allowed]


def main(argv: list[str] | None = None) -> int:
    """Entry point; reads the report from stdin."""
    parser = argparse.ArgumentParser(description=__doc__.split("\n", 1)[0])
    parser.add_argument("--label", required=True)
    parser.add_argument("--expected", required=True, type=Path)
    args = parser.parse_args(argv)
    try:
        problems = judge(sys.stdin.read(), load_allowed(args.expected.read_text(encoding="utf-8")))
    except (LintError, OSError) as exc:
        print(f"flatpak-lint-check[{args.label}]: {exc}", file=sys.stderr)
        return 2
    for problem in problems:
        print(f"flatpak-lint-check[{args.label}]: {problem}", file=sys.stderr)
    if problems:
        return 1
    print(f"flatpak-lint-check[{args.label}]: clean")
    return 0


if __name__ == "__main__":
    sys.exit(main())
