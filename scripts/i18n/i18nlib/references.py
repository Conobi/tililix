"""Reference translations from installed GNOME catalogues (`reference_domains`).

Matching is pure; `load_references` is the one effect (reading `.mo` files).
"""

import re
import struct
import sys
from collections.abc import Iterable
from dataclasses import dataclass
from pathlib import Path

import polib

from .codes import checked_code, checked_domain

MAX_REFERENCES = 8
PER_TERM = 3
_TRAILING_RE = re.compile(r"(?:…|\.\.\.|:|\s)+$")


@dataclass(frozen=True)
class Ref:
    """One singular msgid/msgstr pair from a reference domain."""

    domain: str
    msgid: str
    msgstr: str

    def to_json(self) -> dict:
        """The request's `references[]` object."""
        return {"domain": self.domain, "msgid": self.msgid, "msgstr": self.msgstr}


def normalise(msgid: str) -> str:
    """Mnemonic `_` removed, trailing `…`/`...`/`:` removed, casefolded."""
    return _TRAILING_RE.sub("", msgid.replace("_", "")).strip().casefold()


class ReferenceIndex:
    """Exact-match and per-glossary-term lookups over a language's references."""

    def __init__(self, refs: Iterable[Ref], terms: Iterable[str]):
        """Index `refs` by normalised msgid and keep the three shortest hits per term."""
        self.exact: dict[str, list[Ref]] = {}
        refs = list(refs)
        for ref in refs:
            self.exact.setdefault(normalise(ref.msgid), []).append(ref)
        self.by_term: dict[str, list[Ref]] = {}
        for term in terms:
            pattern = re.compile(rf"(?<!\w){re.escape(term.casefold())}(?!\w)")
            hits = [r for r in refs if pattern.search(normalise(r.msgid))]
            hits.sort(key=lambda r: (len(r.msgid), r.domain, r.msgid))
            self.by_term[term] = hits[:PER_TERM]

    def lookup(self, msgid: str) -> list[Ref]:
        """Exact normalised matches first, then term matches; deduplicated, at most 8."""
        found = list(self.exact.get(normalise(msgid), []))
        folded = msgid.casefold()
        for term, hits in self.by_term.items():
            if re.search(rf"(?<!\w){re.escape(term.casefold())}(?!\w)", folded):
                found.extend(hits)
        unique = list(dict.fromkeys(found))
        return unique[:MAX_REFERENCES]


def load_references(locale_root: Path, code: str, domains: Iterable[str]) -> list[Ref]:
    """Singular, translated entries of each installed `<domain>.mo` for `code`, in domain order.

    A corrupt `.mo` is skipped with a warning on stderr: references are hints,
    not worth failing the run. Raises CodeError for a path-like code or domain.
    """
    refs = []
    for domain in domains:
        path = locale_root / checked_code(code) / "LC_MESSAGES" / f"{checked_domain(domain)}.mo"
        if not path.is_file():
            continue
        try:
            entries = list(polib.mofile(str(path)))
        except (OSError, ValueError, struct.error, IndexError) as err:
            print(f"warning: skipping unreadable {path}: {err}", file=sys.stderr)
            continue
        for entry in entries:
            if entry.msgid and entry.msgstr and not entry.msgid_plural:
                refs.append(Ref(domain, entry.msgid, entry.msgstr))
    return refs
