#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.12"
# dependencies = ["polib"]
# ///
"""Translation checks. Exit 0: clean; 1: findings; 2: usage or configuration error.

Usage: check.py [CHECK] [FILE…]

CHECK is one of the registered checks or `all` (default: every one but
`pot` and `complete`, which release-gate.py runs). FILE… limits the
source checks to those files and `notes` to entries referenced from them.
"""

from __future__ import annotations

import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))

from i18nlib import check_env, check_errors, check_markup, check_notes, check_unmarked
from i18nlib.catalog_checks import check_complete, check_merged, check_msgfmt, check_pot, check_safety

ROOT = Path(__file__).resolve().parents[2]
# name → fn(root, only) returning printable findings (one per line); `all`
# runs them in this order, catalogue checks before source checks.
CHECKS = {
    "pot": check_pot,
    "merged": check_merged,
    "notes": check_notes.run,
    "msgfmt": check_msgfmt,
    "safety": check_safety,
    "unmarked": check_unmarked.run,
    "markup": check_markup.run,
    "env": check_env.run,
    "errors": check_errors.run,
    "complete": check_complete,
}
# Run only by name and by release-gate.py: a branch that adds English strings
# fails both until update-pot.py and translate.py run on main.
RELEASE_ONLY = {"pot", "complete"}


def main(argv: list[str], root: Path = ROOT) -> int:
    """Runs the selected checks and prints one line per finding."""
    name = argv[0] if argv and not argv[0].endswith(".rs") else "all"
    files = argv[1:] if argv and not argv[0].endswith(".rs") else argv
    if name != "all" and name not in CHECKS:
        print(
            f"usage: check.py [{'|'.join([*CHECKS, 'all'])}] [FILE…]", file=sys.stderr
        )
        return 2
    only = [
        Path(f) if Path(f).is_absolute() else (Path.cwd() / f) for f in files
    ] or None
    if only is not None:
        missing = [str(p) for p in only if not p.exists()]
        if missing:
            print(f"check.py: no such file: {', '.join(missing)}", file=sys.stderr)
            return 2
    selected = [c for c in CHECKS if c not in RELEASE_ONLY] if name == "all" else [name]
    total = 0
    for check in selected:
        try:
            findings = CHECKS[check](root, only)
        except (ValueError, OSError) as e:
            print(f"check.py {check}: {e}", file=sys.stderr)
            return 2
        for f in findings:
            print(f)
        total += len(findings)
        print(f"{check}: {len(findings)} finding(s)", file=sys.stderr)
    return 1 if total else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
