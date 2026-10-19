"""Translator-note grammar: parse, render, and lint a catalogue's notes.

    Translators: [kind, flag…] Location › Path. Purpose. {x}: meaning, e.g. `v`. Max N chars.

xgettext stores a note's `//` lines as separate `#.` lines; they are joined
with single spaces. One entry may carry several notes (one per call site).
"""

import re
from dataclasses import dataclass, field

from .placeholders import names_of, scan
from .textrules import MARKUP_HINT_RE, mnemonic_count

KINDS = (
    "button", "menu-item", "tooltip", "window-title", "dialog-heading", "dialog-body",
    "dialog-response", "group-title", "group-description", "row-title", "row-subtitle",
    "option", "check-label", "label", "placeholder", "toast", "banner", "status", "error",
    "a11y-name", "a11y-description", "default-title", "notification", "desktop", "about",
)
FLAGS = ("mnemonic", "markup", "physical", "security", "semicolon-list")
TAG = "Translators:"
_HEAD_RE = re.compile(r"Translators: \[([^\]]*)\] (.*)", re.S)
_MAX_RE = re.compile(r"(?:^| )Max ([1-9][0-9]*) chars\.$")
_FIRST_PH_RE = re.compile(r"(?:^| )\{[A-Za-z_][A-Za-z0-9_]*\}: ")
_PH_RE = re.compile(
    r"\{([A-Za-z_][A-Za-z0-9_]*)\}: ((?:(?!\. )[^`])+?)(?:, e\.g\. `([^`]*)`)?\."
    r"(?= \{[A-Za-z_][A-Za-z0-9_]*\}: |$)"
)
_BAD_SENTENCE_RE = re.compile(r"(?:^|[.?!] )(?:\{|Max [0-9])")
CTXT_RE = re.compile(r"[a-z][a-z0-9-]*")


class NoteError(ValueError):
    """A note that does not follow the grammar."""


@dataclass(frozen=True)
class Placeholder:
    """One documented `{name}`; `example` is None when the note gives none."""

    name: str
    meaning: str
    example: str | None = None


@dataclass(frozen=True)
class Note:
    """A parsed translator note; `raw` (the joined source text) is not compared."""

    kind: str
    flags: tuple[str, ...]
    location: str
    purpose: str
    placeholders: tuple[Placeholder, ...] = ()
    max_chars: int | None = None
    raw: str = field(default="", compare=False)

    def to_json(self) -> dict:
        """The note as the request schema's `notes[]` object."""
        return {
            "kind": self.kind,
            "flags": list(self.flags),
            "location": self.location,
            "purpose": self.purpose,
            "placeholders": [
                {"name": p.name, "meaning": p.meaning, "example": p.example} for p in self.placeholders
            ],
            "max_chars": self.max_chars,
            "raw": self.raw or render_note(self),
        }


def render_note(note: Note) -> str:
    """The canonical one-line text of `note`; `parse_note` inverts it."""
    head = ", ".join((note.kind, *note.flags))
    parts = [f"{TAG} [{head}] {note.location}. {note.purpose}"]
    for p in note.placeholders:
        example = f", e.g. `{p.example}`" if p.example is not None else ""
        parts.append(f"{{{p.name}}}: {p.meaning}{example}.")
    if note.max_chars is not None:
        parts.append(f"Max {note.max_chars} chars.")
    return " ".join(parts)


def parse_note(text: str) -> Note:
    """Parse one joined note; raises NoteError naming the first violation."""
    head = _HEAD_RE.fullmatch(text)
    if not head:
        raise NoteError(f"note must start with '{TAG} [kind] ': {text[:60]!r}")
    kind, *flags = head.group(1).split(", ")
    if kind not in KINDS:
        raise NoteError(f"unknown kind {kind!r}")
    for flag in flags:
        if flag not in FLAGS:
            raise NoteError(f"unknown flag {flag!r}")
    if len(set(flags)) != len(flags):
        raise NoteError("duplicate flag")
    rest = head.group(2)
    cut = rest.find(". ")
    location = rest[:cut]
    if cut <= 0 or location != location.strip():
        raise NoteError("location must be followed by '. ' and the purpose")
    body = rest[cut + 2 :]
    max_chars = None
    if match := _MAX_RE.search(body):
        max_chars = int(match.group(1))
        body = body[: match.start()]
    split = _FIRST_PH_RE.search(body)
    purpose, ph_text = (body[: split.start()], body[split.start() :].lstrip(" ")) if split else (body, "")
    if not purpose or purpose != purpose.strip() or purpose[-1] not in ".?!":
        raise NoteError("purpose must be one or more sentences")
    if _BAD_SENTENCE_RE.search(purpose):
        raise NoteError("a purpose sentence starts with '{' or 'Max <digit>'")
    placeholders, pos = [], 0
    while pos < len(ph_text):
        match = _PH_RE.match(ph_text, pos)
        if not match:
            raise NoteError(f"malformed placeholder description: {ph_text[pos:pos + 40]!r}")
        placeholders.append(Placeholder(*match.groups()))
        pos = match.end() + 1
    names = [p.name for p in placeholders]
    if len(set(names)) != len(names):
        raise NoteError("placeholder documented twice")
    return Note(kind, tuple(flags), location, purpose, tuple(placeholders), max_chars, raw=text)


def split_notes(comment: str) -> list[str]:
    """Group a `#.` comment block into joined note texts, one per `Translators:` line."""
    groups: list[list[str]] = []
    for line in comment.splitlines():
        line = line.strip()
        if not line:
            continue
        if line.startswith(TAG) or not groups:
            groups.append([line])
        else:
            groups[-1].append(line)
    return [" ".join(group) for group in groups]


def entry_notes(entry) -> list[Note]:
    """Parsed notes of a polib entry; raises NoteError on the first bad one."""
    return [parse_note(text) for text in split_notes(entry.comment or "")]


def lenient_notes(entry) -> list[Note]:
    """The notes of `entry` that parse; bad ones are dropped (`--allow-bad-notes`)."""
    notes = []
    for text in split_notes(entry.comment or ""):
        try:
            notes.append(parse_note(text))
        except NoteError:
            pass
    return notes


def check_entry(entry) -> list[str]:
    """Lint one catalogue entry's notes against its msgid (the `notes` check rules)."""
    errors = []
    if not entry.msgid:
        return ["empty msgid"]
    if entry.msgctxt is not None and not CTXT_RE.fullmatch(entry.msgctxt):
        errors.append(f"msgctxt {entry.msgctxt!r} must match [a-z][a-z0-9-]*")
    if "c-format" in entry.flags:
        errors.append("c-format flag (a '%' in a msgid is literal)")
    texts = (entry.msgid, entry.msgid_plural)
    if any(scan(text).stray for text in texts if text):
        errors.append("'{}', '{0}', a format spec or a lone brace in the msgid")
    if "rust-format" not in entry.flags and any("{" in t or "}" in t for t in texts if t):
        errors.append("braces in an entry without the rust-format flag")
    if entry.msgid_plural and "n" not in names_of(entry.msgid_plural):
        errors.append("plural msgid must name its count {n}")
    try:
        notes = entry_notes(entry)
    except NoteError as err:
        return errors + [str(err)]
    if not notes:
        return errors + (["no translator note"] if entry.occurrences else [])
    used = names_of(*texts)
    has_mnemonic = any(mnemonic_count(t) for t in texts if t)
    if any(mnemonic_count(t) > 1 for t in texts if t):
        errors.append("more than one '_' mnemonic in the msgid")
    has_markup = any(MARKUP_HINT_RE.search(t) for t in texts if t)
    for note in notes:
        documented = {p.name for p in note.placeholders}
        if documented != used:
            errors.append(f"documents {sorted(documented)} but the msgid uses {sorted(used)}")
        if ("mnemonic" in note.flags) != bool(has_mnemonic):
            errors.append("mnemonic flag must be present iff the msgid has a '_' mnemonic")
        if ("markup" in note.flags) != bool(has_markup):
            errors.append("markup flag must be present iff the msgid has a tag or entity")
    if len(kinds := {note.kind for note in notes}) > 1:
        errors.append(f"notes of different kinds {sorted(kinds)}: give each role its own msgctxt")
    return errors


def check_entries(entries) -> list[str]:
    """`file:line: msgid: problem` lines for every non-obsolete entry that fails."""
    problems = []
    for entry in entries:
        if entry.obsolete:
            continue
        where = f"{entry.occurrences[0][0]}:{entry.occurrences[0][1]}" if entry.occurrences else "?"
        problems.extend(f"{where}: {entry.msgid!r}: {err}" for err in check_entry(entry))
    return problems
