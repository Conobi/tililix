"""check.py's catalogue checks: pot freshness, merge state and msgfmt validity.

Each check takes the repository root (and check.py's `only` file filter,
which they ignore) and returns one line per failure; an empty list means
pass. They run gettext tools with English diagnostics and
never write to the tree.
"""

from __future__ import annotations

import os
import shutil
import subprocess
from pathlib import Path

from .codes import CodeError, checked_code
from .pofile import MSGFMT_CHECKS



def _is_code(stem: str) -> bool:
    """Whether `stem` is a whole language code (`checked_code`, no trailing newline)."""
    try:
        checked_code(stem)
    except CodeError:
        return False
    return True


def po_files(po_dir: Path) -> list[Path]:
    """The shipped catalogues: `po/*.po`, sorted; hidden temp files never count."""
    return sorted(p for p in po_dir.glob("*.po") if not p.name.startswith("."))


def _run(argv: list[str], cwd: Path) -> subprocess.CompletedProcess[bytes]:
    """Runs a tool in the C locale (stable diagnostics); a non-zero exit is returned, not raised."""
    env = {**os.environ, "LC_ALL": "C", "LANGUAGE": ""}
    return subprocess.run(argv, cwd=cwd, env=env, capture_output=True, check=False)


def _missing(*tools: str) -> list[str]:
    """One failure line per gettext tool absent from PATH."""
    return [f"{tool} not found: install gettext" for tool in tools if shutil.which(tool) is None]


def check_pot(root: Path, only: list[Path] | None = None) -> list[str]:
    """Fails when `update-pot.py --check` reports the committed pot stale.

    The comparison (ignoring POT-Creation-Date) lives in update-pot.py, so the
    check and the generator cannot disagree. `only` (check.py's file filter)
    is ignored: the pot covers the whole tree.
    """
    proc = _run([str(root / "scripts" / "i18n" / "update-pot.py"), "--check"], root)
    if proc.returncode == 0:
        return []
    output = (proc.stdout + proc.stderr).decode("utf-8", "replace").strip().splitlines()
    return ["po/tililix.pot is stale: run scripts/i18n/update-pot.py", *output[-5:]]


def check_merged(root: Path, only: list[Path] | None = None) -> list[str]:
    """Fails for each po that differs byte-for-byte from `msgmerge --previous` of itself and the pot.

    `only` is ignored: every po is checked.
    """
    files = po_files(root / "po")
    if not files:
        return []
    failures = _missing("msgmerge")
    if failures:
        return failures
    pot = root / "po" / "tililix.pot"
    for po in files:
        proc = _run(["msgmerge", "--quiet", "--previous", "--no-fuzzy-matching", "-o", "-", str(po), str(pot)], root)
        if proc.returncode != 0:
            failures.append(f"po/{po.name}: msgmerge failed: {proc.stderr.decode('utf-8', 'replace').strip()}")
        elif proc.stdout != po.read_bytes():
            failures.append(f"po/{po.name}: not merged with the pot: run scripts/i18n/update-pot.py")
    return failures


def check_msgfmt(root: Path, only: list[Path] | None = None) -> list[str]:
    """Fails for each po whose name is no language code or that `msgfmt` with MSGFMT_CHECKS rejects.

    `only` is ignored: every po is checked.
    """
    files = po_files(root / "po")
    if not files:
        return []
    failures = _missing("msgfmt")
    if failures:
        return failures
    for po in files:
        if not _is_code(po.stem):
            failures.append(f"po/{po.name}: file name is not a language code")
            continue
        proc = _run(["msgfmt", *MSGFMT_CHECKS, "-o", os.devnull, str(po)], root)
        if proc.returncode != 0:
            failures.append(f"po/{po.name}: msgfmt -c rejects it")
            errors = [line for line in proc.stderr.decode("utf-8", "replace").splitlines() if "warning:" not in line]
            failures.extend(f"  {line}" for line in errors[:10])
    return failures
