"""Glossary filling for `translate.py glossary` (pure): reference picks, request
entries for the backend, and a comment-preserving edit of `languages.toml`."""

import json
import re
import tomllib
from collections import Counter

from .model import entry_key
from .notes import Note
from .references import Ref, ReferenceIndex, normalise

CONTEXT = "glossary"
_NOTE = Note("label", (), "Glossary",
             "A term used throughout the Tililix interface. Give the one translation to use everywhere, in its base form.")
_BARE_KEY_RE = re.compile(r"[A-Za-z0-9_-]+")


class GlossaryEditError(ValueError):
    """The edited `languages.toml` would not hold exactly the intended change."""


def missing_terms(standard: tuple[str, ...], glossary: tuple[tuple[str, str], ...]) -> list[str]:
    """Standard and listed terms whose target is absent or empty, in a stable order."""
    existing = dict(glossary)
    terms = list(dict.fromkeys([*standard, *existing]))
    return [t for t in terms if not existing.get(t)]


def clean_target(msgstr: str) -> str:
    """A reference msgstr without mnemonic (`_`, CJK `(_X)`) or trailing `…`/`:`."""
    text = re.sub(r"\(_.\)$", "", msgstr).replace("_", "")
    return normalise_trailing(text)


def normalise_trailing(text: str) -> str:
    """`text` without trailing `…`, `...`, `:` or spaces."""
    return re.sub(r"(?:…|\.\.\.|:|\s)+$", "", text).strip()


def pick_reference(refs: list[Ref], term: str) -> str | None:
    """The most common translation among references whose msgid is the term
    (exact spelling preferred over a case-insensitive match)."""
    exact = [r for r in refs if normalise_trailing(r.msgid.replace("_", "")) == term]
    loose = [r for r in refs if normalise(r.msgid) == term.casefold()]
    for group in (exact, loose):
        counts = Counter(clean_target(r.msgstr) for r in group if clean_target(r.msgstr))
        if counts:
            return counts.most_common(1)[0][0]
    return None


def glossary_entry(term: str, index: ReferenceIndex | None) -> dict:
    """A request entry asking for the translation of one glossary term."""
    return {
        "key": entry_key(CONTEXT, term, None), "msgctxt": CONTEXT, "msgid": term, "msgid_plural": None,
        "notes": [_NOTE.to_json()], "locations": [], "placeholders": [], "plural_slots": None,
        "previous": None, "references": [r.to_json() for r in index.lookup(term)] if index else [],
        "feedback": [],
    }


def _key_repr(term: str) -> str:
    """A TOML key: bare when possible, else a quoted string."""
    return term if _BARE_KEY_RE.fullmatch(term) else json.dumps(term, ensure_ascii=False)


def _is_header(line: str) -> bool:
    """Whether a TOML line opens a table."""
    return line.lstrip().startswith("[")


def insert_targets(text: str, code: str, targets: dict[str, str]) -> str:
    """`text` with `targets` written into `[lang.<code>.glossary]`: empty values are
    filled, absent keys appended, the table created if needed; nothing else changes."""
    existing = tomllib.loads(text).get("lang", {}).get(code, {}).get("glossary", {})
    targets = {t: v for t, v in targets.items() if not existing.get(t)}
    lines = text.splitlines(keepends=True)
    if lines and not lines[-1].endswith("\n"):
        lines[-1] += "\n"
    new = {t: f"{_key_repr(t)} = {json.dumps(v, ensure_ascii=False)}\n" for t, v in targets.items()}
    table = f"[lang.{code}.glossary]"
    start = next((i for i, l in enumerate(lines) if l.split("#")[0].strip() == table), None)
    if start is None:
        block = next((i for i, l in enumerate(lines) if l.split("#")[0].strip() == f"[lang.{code}]"), None)
        if block is None:
            raise GlossaryEditError(f"[lang.{code}] not found")
        end = next((i for i in range(block + 1, len(lines))
                    if _is_header(lines[i]) and not lines[i].strip().startswith(f"[lang.{code}.")), len(lines))
        while end > block + 1 and not lines[end - 1].strip():
            end -= 1
        lines[end:end] = [table + "\n", *new.values()]
    else:
        end = next((i for i in range(start + 1, len(lines)) if _is_header(lines[i])), len(lines))
        append = []
        for term, line in new.items():
            empty = re.compile(rf"\s*{re.escape(_key_repr(term))}\s*=\s*\"\"\s*(#.*)?\n")
            hit = next((i for i in range(start + 1, end) if empty.fullmatch(lines[i])), None)
            if hit is None:
                append.append(line)
            else:
                lines[hit] = line
        last = end
        while last > start + 1 and not lines[last - 1].strip():
            last -= 1
        lines[last:last] = append
    result = "".join(lines)
    _verify(text, result, code, targets)
    return result


def _verify(old_text: str, new_text: str, code: str, targets: dict[str, str]) -> None:
    """Re-parse both texts; raise unless only the intended glossary targets changed."""
    old, new = tomllib.loads(old_text), tomllib.loads(new_text)
    old_gloss = old["lang"][code].pop("glossary", {})
    new_gloss = new["lang"][code].pop("glossary", {})
    expected = {**old_gloss, **{t: v for t, v in targets.items() if not old_gloss.get(t)}}
    if old != new or new_gloss != expected:
        raise GlossaryEditError("languages.toml edit changed more than the missing glossary targets")
