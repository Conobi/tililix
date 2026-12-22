"""Export: pick the entries that need a translation and build requests (pure)."""

from dataclasses import dataclass, field

from .consistency import surface
from .languages import Language
from .model import entry_key, note_hash, out_hash, parse_tag
from .notes import entry_notes, lenient_notes, split_notes
from .placeholders import names_of
from .plural import PluralForms, parse_plural_forms, sample_slots
from .references import ReferenceIndex
from .schema import REQUEST_ID

CREDITS = "translator-credits"


@dataclass(frozen=True)
class Target:
    """Where a translation goes back: the entry's identity at export time."""

    key: str
    msgctxt: str | None
    msgid: str
    msgid_plural: str | None
    note: str


@dataclass(frozen=True)
class Export:
    """Request entries in catalogue order, their merge targets by key, and the
    catalogue's existing singular translations (see `consistency`)."""

    entries: list[dict]
    targets: dict[str, Target]
    known: list[dict] = field(default_factory=list)


def plural_of(entry) -> str | None:
    """polib's `""` for a singular entry, as None."""
    return entry.msgid_plural or None


def forms_of(entry) -> list[str]:
    """The entry's msgstr forms in slot order."""
    if plural_of(entry) is None:
        return [entry.msgstr]
    return [entry.msgstr_plural[i] for i in sorted(entry.msgstr_plural)]


def has_content(entry) -> bool:
    """False for entries with no letters and no placeholders (nothing to translate)."""
    text = entry.msgid + (entry.msgid_plural or "")
    return any(c.isalpha() for c in text) or bool(names_of(entry.msgid, plural_of(entry)))


def is_machine(entry) -> bool:
    """Tagged `state=machine` and still holding the text the pipeline wrote: the tag's `out` matches the msgstr.

    Anything else, tagged or not, is human: an edit changes the text, not the tag. A tag without `out`
    predates `translate.py migrate-tags` and is not machine until migrated.
    """
    tag = parse_tag(entry.tcomment)
    return (tag is not None and tag.get("state") == "machine"
            and tag.get("out") == out_hash(forms_of(entry)))


def is_partial(entry) -> bool:
    """A plural with some forms translated and some empty: a person's unfinished work, the pipeline fills all or none."""
    forms = forms_of(entry)
    return any(forms) and not all(forms)


def needs_translation(entry) -> bool:
    """Untranslated or partly translated, or machine-translated from a different source or note.

    A complete human translation is never selected, whatever its tag says. Nor is a fuzzy entry
    holding any text: only a person marks one ("Needs editing" in Weblate), so it is theirs to finish.
    """
    if entry.obsolete or entry.msgid in ("", CREDITS) or not has_content(entry):
        return False
    forms = forms_of(entry)
    if "fuzzy" in entry.flags and any(forms):
        return False
    if not all(forms) or not forms:
        return True
    if not is_machine(entry):
        return False
    tag = parse_tag(entry.tcomment)
    key = entry_key(entry.msgctxt, entry.msgid, plural_of(entry))
    return tag.get("src") != key or tag.get("note") != note_hash(split_notes(entry.comment or ""))


def plural_forms_for(po, lang: Language) -> PluralForms:
    """The language's `plural_forms` override, else the po header; raises PluralError."""
    forms = parse_plural_forms(lang.plural_forms or po.metadata.get("Plural-Forms"))
    sample_slots(forms)
    return forms


def _previous(entry) -> dict | None:
    """The request's `previous`: `#|` lines and, for a partly translated plural, the forms it has."""
    forms = forms_of(entry) if is_partial(entry) else []
    if not entry.previous_msgid and not forms:
        return None
    return {
        "msgid": entry.previous_msgid or entry.msgid,
        "msgid_plural": entry.previous_msgid_plural or plural_of(entry),
        "msgstr": forms,
    }


def translated_singular(entry) -> bool:
    """A live, non-fuzzy singular entry with a translation."""
    return (not entry.obsolete and entry.msgid not in ("", CREDITS) and plural_of(entry) is None
            and bool(entry.msgstr) and "fuzzy" not in entry.flags)


def request_entry(entry, slots: list[list[int]], refs: ReferenceIndex | None, lenient: bool) -> dict:
    """One request `entries[]` object for a polib entry."""
    plural = plural_of(entry)
    notes = lenient_notes(entry) if lenient else entry_notes(entry)
    return {
        "key": entry_key(entry.msgctxt, entry.msgid, plural),
        "msgctxt": entry.msgctxt,
        "msgid": entry.msgid,
        "msgid_plural": plural,
        "notes": [note.to_json() for note in notes],
        "locations": [f"{path}:{line}" if line else path for path, line in entry.occurrences],
        "placeholders": sorted(names_of(entry.msgid, plural)),
        "plural_slots": None if plural is None else [
            {"index": i, "sample_n": samples} for i, samples in enumerate(slots)
        ],
        "previous": _previous(entry),
        "references": [ref.to_json() for ref in refs.lookup(entry.msgid)] if refs else [],
        "feedback": [],
    }


def export(po, plural: PluralForms, refs: ReferenceIndex | None, lenient: bool = False) -> Export:
    """Every entry `needs_translation` selects, in catalogue order."""
    slots = sample_slots(plural)
    entries, targets, known = [], {}, []
    for entry in po:
        if not needs_translation(entry):
            if translated_singular(entry):
                known.append({"key": entry_key(entry.msgctxt, entry.msgid, None), "msgctxt": entry.msgctxt,
                              "msgid": entry.msgid, "msgstr": [entry.msgstr],
                              "surface": surface([n.to_json() for n in lenient_notes(entry)])})
            continue
        item = request_entry(entry, slots, refs, lenient)
        entries.append(item)
        targets[item["key"]] = Target(
            item["key"], entry.msgctxt, entry.msgid, plural_of(entry),
            note_hash(split_notes(entry.comment or "")),
        )
    return Export(entries, targets, known)


def entry_chars(entry: dict) -> int:
    """Batch budget cost: msgid, plural and note text."""
    return len(entry["msgid"]) + len(entry["msgid_plural"] or "") + sum(len(n["raw"]) for n in entry["notes"])


def batches(entries: list[dict], max_count: int, max_chars: int) -> list[list[dict]]:
    """Greedy split in order; an entry over the char budget gets its own batch."""
    out: list[list[dict]] = []
    current: list[dict] = []
    used = 0
    for entry in entries:
        cost = entry_chars(entry)
        if current and (len(current) >= max_count or used + cost > max_chars):
            out.append(current)
            current, used = [], 0
        current.append(entry)
        used += cost
    if current:
        out.append(current)
    return out


def build_request(lang: Language, plural: PluralForms, style_guide: str,
                  do_not_translate: tuple[str, ...], entries: list[dict]) -> dict:
    """A complete request for one batch of one language."""
    return {
        "schema": REQUEST_ID,
        "language": {
            "code": lang.code, "name": lang.name, "formality": lang.formality,
            "direction": lang.direction, "confidence": lang.confidence,
            "plural_forms": plural.source, "nplurals": plural.nplurals, "notes": lang.notes,
        },
        "style_guide": style_guide,
        "glossary": [{"source": s, "target": t} for s, t in lang.glossary if t],
        "do_not_translate": list(do_not_translate),
        "already_used": [],
        "entries": entries,
    }
