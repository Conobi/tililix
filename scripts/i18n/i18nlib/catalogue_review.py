"""Per-language catalogue review: the model sees every translated entry at once
and proposes corrections, which are treated as untrusted model output.

A correction reaches the po only after the checks a fresh translation goes
through (typography, then `check_forms`; the back-translation review for
`security` entries), and only one correction per entry is considered.
Effects enter through the `backend` and `commit` arguments, as in `pipeline`.
"""

import json
from collections.abc import Callable
from dataclasses import dataclass, field

from .backends import CATALOGUE_REVIEW, Backend, BackendError, Task
from .export import (
    CREDITS, Export, Target, forms_of, has_content, is_machine, needs_translation, plural_of, request_entry,
)
from .merge import MergeResult
from .model import entry_key, note_hash
from .notes import split_notes
from .pipeline import Job, commit_bisecting, review
from .plural import PluralForms, sample_slots
from .prompt import CATALOGUE_REVIEW_INSTRUCTIONS
from .schema import CATALOGUE_REVIEW_REQUEST_ID, CATALOGUE_REVIEW_RESPONSE
from .validate import check_forms, typeset

Commit = Callable[[dict[str, list[str]]], MergeResult]
DEFAULT_MAX_CHARS = 200_000
_PAYLOAD_FIELDS = ("key", "msgctxt", "msgid", "msgid_plural", "notes", "plural_slots", "msgstr")


@dataclass
class ReviewReport:
    """One language's review: per-request failures, and every proposed correction
    as applied or rejected (with its `cause`); keys and catalogue text only."""

    requests: int = 0
    errors: list[str] = field(default_factory=list)
    proposed: int = 0
    applied: list[dict] = field(default_factory=list)
    rejected: list[dict] = field(default_factory=list)

    def to_json(self) -> dict:
        """The report's `review` section."""
        return dict(self.__dict__)

    @property
    def failed(self) -> bool:
        """Every request failed (backend or malformed reply): nothing was reviewed."""
        return self.requests > 0 and len(self.errors) == self.requests


def reviewable(entry, include_human: bool = False) -> bool:
    """A live, complete, non-fuzzy translation that no rerun is about to replace,
    and machine (`is_machine`) unless `include_human`.

    Reviewing a human translation, one edited after the pipeline wrote it or
    written by hand, would overwrite a person's work with a model's.
    """
    if not include_human and not is_machine(entry):
        return False
    return (not entry.obsolete and "fuzzy" not in entry.flags and entry.msgid not in ("", CREDITS) and has_content(entry)
            and not needs_translation(entry) and all(forms_of(entry)))


def review_entries(po, plural: PluralForms, lenient: bool = False, include_human: bool = False,
                   only: set[str] | None = None) -> Export:
    """Every reviewable entry as a request entry carrying its current `msgstr`
    forms, in catalogue order, with merge targets for the corrections; with
    `only`, just the entries whose request key is in it."""
    slots = sample_slots(plural)
    entries, targets = [], {}
    for entry in po:
        if not reviewable(entry, include_human):
            continue
        if only is not None and entry_key(entry.msgctxt, entry.msgid, plural_of(entry)) not in only:
            continue
        item = {**request_entry(entry, slots, None, lenient), "msgstr": forms_of(entry)}
        entries.append(item)
        targets[item["key"]] = Target(item["key"], entry.msgctxt, entry.msgid, plural_of(entry),
                                      note_hash(split_notes(entry.comment or "")))
    return Export(entries, targets)


def payload_entry(entry: dict) -> dict:
    """What the model sees of one entry: its notes parsed, without the raw text
    that repeats them (a quarter of a catalogue's size)."""
    payload = {name: entry[name] for name in _PAYLOAD_FIELDS}
    payload["notes"] = [{k: v for k, v in note.items() if k != "raw"} for note in entry["notes"]]
    return payload


def review_request(base: dict, entries: list[dict]) -> dict:
    """A catalogue-review request: the trusted guidance of `base` (a translation
    request) and `entries` with their current translations."""
    return {
        "schema": CATALOGUE_REVIEW_REQUEST_ID,
        "language": base["language"],
        "style_guide": base["style_guide"],
        "glossary": base["glossary"],
        "do_not_translate": base["do_not_translate"],
        "entries": [payload_entry(e) for e in entries],
    }


def _cost(entry: dict) -> int:
    """Characters `entry` adds to a request."""
    return len(json.dumps(payload_entry(entry), ensure_ascii=False))


def review_parts(entries: list[dict], max_chars: int) -> list[list[dict]]:
    """`entries` as one part, or split under `max_chars` without separating the
    entries of one note location (a surface whose strings must read as a set);
    a location larger than the cap is split by entries."""
    groups: dict[str, list[dict]] = {}
    for entry in entries:
        location = entry["notes"][0]["location"] if entry["notes"] else f"\0{entry['key']}"
        groups.setdefault(location, []).append(entry)
    parts: list[list[dict]] = []
    current: list[dict] = []
    used = 0
    for group in groups.values():
        cost = sum(map(_cost, group))
        if current and used + cost > max_chars:
            parts.append(current)
            current, used = [], 0
        if cost <= max_chars:
            current.extend(group)
            used += cost
            continue
        for entry in group:
            if current and used + _cost(entry) > max_chars:
                parts.append(current)
                current, used = [], 0
            current.append(entry)
            used += _cost(entry)
    return parts + ([current] if current else [])


def _check(job: Job, part: list[dict], reply, report: ReviewReport, number: int) -> tuple[dict, dict]:
    """The corrections of `reply` that pass the translation validators, typeset,
    and every proposed item by key; rejected ones are added to `report`."""
    if errors := CATALOGUE_REVIEW_RESPONSE.errors(reply):
        report.errors.append(f"request {number}: reply does not match the schema: " + "; ".join(errors[:5]))
        return {}, {}
    if reply["language"] != job.language.code:
        report.errors.append(f"request {number}: reply language {reply['language']!r} != {job.language.code!r}")
        return {}, {}
    by_key = {e["key"]: e for e in part}
    accepted: dict[str, list[str]] = {}
    items: dict[str, dict] = {}
    for correction in reply["corrections"]:
        report.proposed += 1
        key = correction["key"]
        entry = by_key.get(key)
        forms, cause = _verdict(job, entry, correction["forms"], key in items)
        item = {"key": key, "msgid": entry["msgid"] if entry else None, "old": entry["msgstr"] if entry else None,
                "new": forms, "reason": correction["reason"]}
        if entry is not None and key not in items:
            items[key] = item
        if cause:
            report.rejected.append({**item, "cause": cause})
        else:
            accepted[key] = forms
    return accepted, items


def _verdict(job: Job, entry: dict | None, forms: list[str], seen: bool) -> tuple[list[str], str | None]:
    """A correction's typeset forms and why it is turned down (None when it passes)."""
    if entry is None:
        return forms, "unknown key"
    if seen:
        return forms, "another correction already changes this entry"
    forms = typeset(entry, forms, job.policy.code)
    if forms == entry["msgstr"]:
        return forms, "no change"
    errors, _ = check_forms(entry, forms, job.policy)
    return forms, "; ".join(errors) or None


def review_catalogue(job: Job, backend: Backend, commit: Commit, max_chars: int = DEFAULT_MAX_CHARS) -> ReviewReport:
    """Review `job.export.entries` (from `review_entries`) part by part and
    commit the corrections that survive every check. A part whose request or
    reply fails is reported and changes nothing; BackendUnavailable propagates."""
    report = ReviewReport()
    for number, part in enumerate(review_parts(job.export.entries, max_chars), 1):
        report.requests += 1
        request = review_request(job.base, part)
        task = Task(CATALOGUE_REVIEW, CATALOGUE_REVIEW_INSTRUCTIONS, request, CATALOGUE_REVIEW_RESPONSE.json_schema())
        try:
            reply = backend.call(task)
        except BackendError as err:
            report.errors.append(f"request {number}: backend: {err}")
            continue
        accepted, items = _check(job, part, reply, report, number)
        for key, failure in review(job, backend, {"entries": part}, accepted).items():
            del accepted[key]
            report.rejected.append({**items[key], "cause": "; ".join(failure.reasons)})
        if not accepted:
            continue
        merged, failed = commit_bisecting(commit, accepted)
        report.rejected.extend({**items[k], "cause": why} for k, why in failed.items())
        report.applied.extend(items[k] for k in merged.applied)
        report.rejected.extend({**items[k], "cause": "entry no longer in the catalogue"} for k in merged.stale)
    return report
