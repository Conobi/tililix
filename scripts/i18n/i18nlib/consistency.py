"""Consistency across a language's catalogue (pure): earlier translations
offered as context, and distinct strings of one surface sharing a translation.

A known translation is `{"key", "msgctxt", "msgid", "msgstr": [forms], "surface"}`,
from the po or accepted earlier in the run; `surface` is the first note's
`[kind] Location.` (None without a note).
"""

import re

SHORT_WORDS = 3  # "short UI string": a label or menu item, reused verbatim elsewhere
_WORD_RE = re.compile(r"[^\W\d_]{3,}")


def surface(notes: list[dict]) -> str | None:
    """`[kind] Location.` of the first note: the place a user sees the string."""
    return f"[{notes[0]['kind']}] {notes[0]['location']}." if notes else None


def _words(text: str) -> set[str]:
    """Casefolded words of three letters or more."""
    return {w.casefold() for w in _WORD_RE.findall(text)}


def already_used(known: list[dict], entries: list[dict], limit: int = 30) -> list[dict]:
    """Earlier translations to show with `entries`: identical msgids (under
    another msgctxt) first, then short strings sharing a word with a msgid, in
    catalogue order, each msgid/translation pair once, at most `limit`."""
    msgids = {e["msgid"] for e in entries}
    words = set().union(*(_words(m) for m in msgids)) if msgids else set()
    same = [k for k in known if k["msgid"] in msgids]
    related = [k for k in known if k["msgid"] not in msgids and len(k["msgid"].split()) <= SHORT_WORDS
               and _words(k["msgid"]) & words]
    out, seen = [], set()
    for item in same + related:
        pair = (item["msgid"], tuple(item["msgstr"]))
        if pair in seen:
            continue
        seen.add(pair)
        out.append({"msgctxt": item["msgctxt"], "msgid": item["msgid"], "msgstr": list(item["msgstr"])})
        if len(out) == limit:
            break
    return out


def collisions(known: list[dict]) -> dict[str, list[str]]:
    """Warnings by key for translations shared by different msgids of one
    surface ("Pink" and "Rose" both "Rose" in a colour menu); items without a
    key (already in the po) only serve as the other side."""
    groups: dict[tuple[str, str], set[str]] = {}
    for item in known:
        if item["surface"] is not None:
            groups.setdefault((item["surface"], item["msgstr"][0].casefold()), set()).add(item["msgid"])
    found: dict[str, list[str]] = {}
    for item in known:
        if item["key"] is None or item["surface"] is None:
            continue
        others = sorted(groups[(item["surface"], item["msgstr"][0].casefold())] - {item["msgid"]})
        if others:
            names = ", ".join(map(repr, others))
            found.setdefault(item["key"], []).append(f"same translation as {names} in {item['surface']}")
    return found
