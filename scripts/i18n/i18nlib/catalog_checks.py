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
import sys
import tempfile
import tomllib
from pathlib import Path

import polib

from .codes import CodeError, checked_code
from .export import forms_of, needs_translation, plural_forms_for, request_entry
from .languages import Languages, parse_languages
from .plural import PluralError, sample_slots
from .pofile import MSGFMT_CHECKS, load_po
from .validate import Policy, structure_errors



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
    """Fails for each po whose content or entry order differs from `msgmerge --previous` of itself and the pot.

    Both sides go through `msgcat`, so line wrapping does not count: Weblate wraps differently.

    `only` is ignored: every po is checked.
    """
    files = po_files(root / "po")
    if not files:
        return []
    failures = _missing("msgmerge", "msgcat")
    if failures:
        return failures
    pot = root / "po" / "tililix.pot"
    for po in files:
        proc = _run(["msgmerge", "--quiet", "--previous", "--no-fuzzy-matching", "--add-location=file",
                     "-o", "-", str(po), str(pot)], root)
        laid_out = _run(["msgcat", "-o", "-", str(po)], root)
        if bad := next((p for p in (proc, laid_out) if p.returncode != 0), None):
            failures.append(f"po/{po.name}: {bad.args[0]} failed: {bad.stderr.decode('utf-8', 'replace').strip()}")
        elif proc.stdout != laid_out.stdout:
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


def _languages(root: Path) -> Languages:
    """The parsed `po/languages.toml` (LanguagesError and TOMLDecodeError are ValueErrors)."""
    return parse_languages(tomllib.loads((root / "po" / "languages.toml").read_text(encoding="utf-8")))


def _misread(root: Path, path: Path, po: polib.POFile) -> list[str]:
    """Entries whose text differs between polib, which the checks read, and the catalogue msgfmt compiles for users.

    The two parse po differently (msgfmt decodes octal and hex escapes, polib keeps them as text), so
    a hidden character would pass every other check.
    """
    if po.metadata.get("Content-Type", "").replace(" ", "").lower() != "text/plain;charset=utf-8":
        return ["the header must declare charset=UTF-8"]
    with tempfile.TemporaryDirectory() as tmp:
        compiled = Path(tmp, "messages.mo")
        proc = _run(["msgfmt", "-o", str(compiled), str(path)], root)
        if proc.returncode != 0:
            return ["msgfmt rejects it: run check.py msgfmt"]
        shown = {(e.msgctxt, e.msgid): forms_of(e) for e in polib.mofile(str(compiled), encoding="utf-8")}
    read = {(e.msgctxt, e.msgid): forms_of(e) for e in po
            if not e.obsolete and "fuzzy" not in e.flags and forms_of(e)[0]}
    return [f"{key[1][:50]!r}: msgfmt compiles it differently: write every character itself, without escape sequences"
            for key in sorted(read.keys() | shown.keys(), key=str) if read.get(key) != shown.get(key)]


def check_safety(root: Path, only: list[Path] | None = None) -> list[str]:
    """Fails for each translation, human or machine, that `structure_errors` rejects.

    Style is not judged: people may word a string as they like. Fuzzy and
    obsolete entries never reach users and are skipped. `only` is ignored.
    """
    langs = _languages(root)
    failures = []
    for path in po_files(root / "po"):
        lang = langs.langs.get(path.stem)
        if lang is None:
            failures.append(f"po/{path.name}: no [lang.{path.stem}] in po/languages.toml")
            continue
        po = load_po(path)
        failures.extend(f"po/{path.name}: {p}" for p in _misread(root, path, po))
        try:
            plural = plural_forms_for(po, lang)
        except PluralError as err:
            failures.append(f"po/{path.name}: Plural-Forms: {err}")
            continue
        policy = Policy(lang.code, plural.nplurals, direction=lang.direction)
        slots = sample_slots(plural)
        for entry in po:
            if entry.obsolete or not entry.msgid or "fuzzy" in entry.flags or not any(forms_of(entry)):
                continue
            request = request_entry(entry, slots, None, lenient=True)
            failures.extend(f"po/{path.name}: {entry.msgid[:50]!r}: {problem}"
                            for problem in structure_errors(request, forms_of(entry), policy))
    return failures


def check_complete(root: Path, only: list[Path] | None = None) -> list[str]:
    """Fails for each entry translate.py would fill, and for each declared language without a po.

    Entries a person marked "Needs editing" are counted on stderr, not failures. `only` is ignored.
    """
    failures = []
    for code in sorted(_languages(root).langs):
        path = root / "po" / f"{code}.po"
        if not path.exists():
            failures.append(f"po/{code}.po: missing: run scripts/i18n/translate.py --lang {code}")
            continue
        po = load_po(path)
        failures.extend(f"po/{code}.po: untranslated: {e.msgid[:50]!r}" for e in po if needs_translation(e))
        if marked := sum(not e.obsolete and "fuzzy" in e.flags and any(forms_of(e)) for e in po):
            print(f"po/{code}.po: {marked} marked as needing editing", file=sys.stderr)
    return failures
