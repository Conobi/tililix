"""Merge transform: validated translations into a po model (pure, in memory).

Never writes `fuzzy`: it removes the flag and the `#|` lines of every entry it
fills, and replaces the entry's `tililix-mt` tag (which records the written text in `out`).
"""

from dataclasses import dataclass, field
from datetime import datetime

from .export import Target, plural_of
from .model import machine_tag, replace_tag
from .tags import drop_human_tags


@dataclass
class MergeResult:
    """Keys written into the po, and keys whose entry no longer exists (stale)."""

    applied: list[str] = field(default_factory=list)
    stale: list[str] = field(default_factory=list)


def apply_translations(po, translations: dict[str, list[str]], targets: dict[str, Target],
                       model: str, now: datetime, plural_forms: str | None = None) -> MergeResult:
    """Write each translation into the entry matching its target's
    (msgctxt, msgid, msgid_plural); `plural_forms` overrides the header value.

    First drops the tag of every hand-edited entry in `po` (see `drop_human_tags`), so a
    commit of the result also cleans the tags the file kept since a translator's edit.
    """
    drop_human_tags(po)
    index = {(e.msgctxt, e.msgid, plural_of(e)): e for e in po if not e.obsolete}
    result = MergeResult()
    for key, forms in translations.items():
        target = targets[key]
        entry = index.get((target.msgctxt, target.msgid, target.msgid_plural))
        is_plural = target.msgid_plural is not None
        if entry is None or (not is_plural and len(forms) != 1):
            result.stale.append(key)
            continue
        if is_plural:
            entry.msgstr_plural = dict(enumerate(forms))
        else:
            entry.msgstr = forms[0]
        if "fuzzy" in entry.flags:
            entry.flags.remove("fuzzy")
        entry.previous_msgctxt = entry.previous_msgid = entry.previous_msgid_plural = None
        entry.tcomment = replace_tag(entry.tcomment, machine_tag(model, now.date().isoformat(), key, target.note, forms))
        result.applied.append(key)
    if result.applied:
        po.metadata["PO-Revision-Date"] = now.strftime("%Y-%m-%d %H:%M%z")
        if plural_forms:
            po.metadata["Plural-Forms"] = plural_forms
    return result
