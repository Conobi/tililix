"""`check.py notes`: every pot entry carries well-formed notes that match its msgid.

The rules are Plan 3's catalogue lint (`i18nlib.notes.check_entry`, also
translate.py's export gate): one implementation. This check adds the rule the
pot alone cannot answer: xgettext flags every braced msgid `rust-format`, so
whether a braced msgid reached a non-`_f` keyword is looked up in the source.
"""

from __future__ import annotations

import tempfile
from pathlib import Path

import polib

from .extract import build_pot
from .notes import check_entry as lint_entry
from .placeholders import names_of
from .rustlex import lex_file, walk
from .sources import FORMAT_KEYWORDS, KEYWORDS, Finding

_PLAIN_KEYWORDS = KEYWORDS - FORMAT_KEYWORDS - {"gettext_noop", "pgettext_noop"}


class SourceKeywords:
    """Which keyword call starts a string literal at `file:line` (cached per file)."""

    def __init__(self, root: Path) -> None:
        self.root = root
        self.cache: dict[str, dict[int, set[str]]] = {}

    def at(self, rel: str, line: int) -> set[str]:
        """Keywords whose call directly holds a string literal on `line` of `rel`."""
        if rel not in self.cache:
            table: dict[int, set[str]] = {}
            path = self.root / rel
            if path.suffix == ".rs" and path.exists():
                for loc in walk(lex_file(path)):
                    if (
                        loc.token.kind == "str"
                        and loc.frames
                        and loc.frames[-1].callee in KEYWORDS
                    ):
                        table.setdefault(loc.token.line, set()).add(
                            loc.frames[-1].callee
                        )
            self.cache[rel] = table
        return self.cache[rel].get(line, set())


def check_entry(
    entry: polib.POEntry, keywords: SourceKeywords
) -> list[tuple[str, int, str]]:
    """(file, line, message) problems of one entry; file/line from its first reference."""
    ref_file, ref_line = (
        (entry.occurrences[0][0], int(entry.occurrences[0][1] or 0))
        if entry.occurrences
        else ("po/tililix.pot", 0)
    )
    problems = lint_entry(entry)
    ids = [entry.msgid] + ([entry.msgid_plural] if entry.msgid_plural else [])
    if names_of(*ids) or any("{{" in t or "}}" in t for t in ids):
        plain_sites = [
            (f, l)
            for f, l in entry.occurrences
            if keywords.at(f, int(l or 0)) & _PLAIN_KEYWORDS
        ]
        if plain_sites:
            f, l = plain_sites[0]
            problems.append(f"braces in a msgid passed to a non-_f keyword at {f}:{l}")
    return [(ref_file, ref_line, p) for p in problems]


def run(root: Path, only: list[Path] | None = None) -> list[Finding]:
    """Checks the strings of the source tree as it is now; `only` keeps entries referenced from those files.

    The committed template has no line numbers and may be older than the sources, so a fresh one is extracted.
    """
    with tempfile.TemporaryDirectory() as tmp:
        pot = Path(tmp, "tililix.pot")
        build_pot(root, pot, lines=True)
        return check_template(root, pot, only)


def check_template(root: Path, pot: Path, only: list[Path] | None = None) -> list[Finding]:
    """The findings for one template whose references carry line numbers."""
    wanted = (
        {p.resolve().relative_to(root.resolve()).as_posix() for p in only}
        if only is not None
        else None
    )
    keywords = SourceKeywords(root)
    findings: list[Finding] = []
    for entry in polib.pofile(str(pot), wrapwidth=0):
        if entry.obsolete or (not entry.msgid and not entry.occurrences):
            continue
        if wanted is not None and not any(f in wanted for f, _ in entry.occurrences):
            continue
        for f, l, msg in check_entry(entry, keywords):
            findings.append(Finding(f, l, "notes", f"{entry.msgid[:50]!r}: {msg}"))
    return sorted(findings)
