"""One language's run: batches → backend → validation → security review → merge.

Effects enter only through the `backend` and `commit` arguments, so the
retry, feedback and reporting logic is tested with in-process stubs.
"""

from collections.abc import Callable
from dataclasses import dataclass, field

from .backends import Backend, BackendError, Task
from .consistency import already_used, collisions, surface
from .export import Export, batches
from .languages import Language
from .merge import MergeResult
from .pofile import ToolError
from .prompt import REVIEW_INSTRUCTIONS, TRANSLATE_INSTRUCTIONS, json_text
from .schema import RESPONSE, REVIEW_REQUEST_ID, REVIEW_RESPONSE
from .validate import Policy, entry_flags, validate_response

Commit = Callable[[dict[str, list[str]]], MergeResult]
BACKEND_REASON = "backend: "


@dataclass(frozen=True)
class Options:
    """Batch limits; `retries` re-sends rejected or missing entries, halving the batch each time."""

    batch_size: int = 40
    batch_chars: int = 12000
    retries: int = 2


@dataclass(frozen=True)
class Job:
    """Everything one language's run needs: `base` is the request minus its entries."""

    language: Language
    policy: Policy
    base: dict
    export: Export


@dataclass
class LangReport:
    """Per-language results; keys are request keys, never secrets. `review` is
    the catalogue review's report section, None when no review ran."""

    code: str
    confidence: str
    exported: int = 0
    translated: list[str] = field(default_factory=list)
    untranslated: dict[str, dict] = field(default_factory=dict)
    warnings: dict[str, dict] = field(default_factory=dict)
    ignored: list[str] = field(default_factory=list)
    stale: list[str] = field(default_factory=list)
    review: dict | None = None

    def to_json(self) -> dict:
        """The report as a JSON-ready dict."""
        return dict(self.__dict__)

    @property
    def backend_failed(self) -> bool:
        """Nothing was translated and every entry's last failure was a backend error
        (as opposed to a reply the validator rejected)."""
        return bool(self.untranslated) and not self.translated and all(
            item["reasons"] and all(r.startswith(BACKEND_REASON) for r in item["reasons"])
            for item in self.untranslated.values())


@dataclass
class Failure:
    """Why an entry's last attempt failed, and the model output that was turned
    down (`rejected`) with its security back-translation; never secrets."""

    reasons: list[str]
    rejected: list[str] | None = None
    back_translation: list[str] | None = None

    def feedback(self) -> list[str]:
        """The entry's `feedback` for the next request. Backend failures are left
        out: no answer was turned down, and the model cannot fix a transport or
        reply-shape problem."""
        quoted = [f"previous answer (rejected): {json_text(self.rejected)}"] if self.rejected else []
        if self.back_translation is not None:
            quoted.append(f"its back-translation: {json_text(self.back_translation)}")
        return [*(r for r in self.reasons if not r.startswith(BACKEND_REASON)), *quoted]

    def to_json(self, msgid: str) -> dict:
        """The report's `untranslated` item."""
        return {"msgid": msgid, "reasons": self.reasons, "rejected": self.rejected,
                "back_translation": self.back_translation}


def review(job: Job, backend: Backend | None, request: dict, accepted: dict[str, list[str]]) -> dict[str, Failure]:
    """Back-translation check of accepted `security` entries; returns the rejected ones.

    Anything short of a "same" verdict keeps the entry English (and retries it).
    """
    entries = [e for e in request["entries"] if e["key"] in accepted and "security" in entry_flags(e)]
    if not entries:
        return {}
    keys = [e["key"] for e in entries]

    def failed(why: str) -> dict[str, Failure]:
        """The same failure for every reviewed key."""
        return {k: Failure([why], accepted[k]) for k in keys}
    if backend is None:
        return failed("security review needs a configured backend")
    payload = {
        "schema": REVIEW_REQUEST_ID,
        "language": {"code": job.language.code, "name": job.language.name},
        "entries": [{"key": e["key"], "msgid": e["msgid"], "msgid_plural": e["msgid_plural"],
                     "msgstr": accepted[e["key"]], "notes": e["notes"]} for e in entries],
    }
    try:
        reply = backend.call(Task("review", REVIEW_INSTRUCTIONS, payload, REVIEW_RESPONSE.json_schema()))
    except BackendError as err:
        return failed(f"security review failed: {err}")
    if REVIEW_RESPONSE.errors(reply) or reply["language"] != job.language.code:
        return failed("security review reply invalid")
    reviews: dict[str, list[dict]] = {}
    for item in reply["reviews"]:
        reviews.setdefault(item["key"], []).append(item)
    rejected = {}
    for key in keys:
        found = reviews.get(key, [])
        if len(found) == 1 and found[0]["verdict"] == "same":
            continue
        if len(found) != 1:
            rejected[key] = Failure([f"security review: {len(found)} verdicts"], accepted[key])
            continue
        item = found[0]
        why = f"security review: verdict {item['verdict']!r}: {item['difference'] or 'no explanation'}"
        rejected[key] = Failure([why], accepted[key], item["back_translation"])
    return rejected


def commit_bisecting(commit: Commit, accepted: dict[str, list[str]]) -> tuple[MergeResult, dict[str, str]]:
    """Commit `accepted`, and the reason each entry that could not be merged failed.

    When msgfmt rejects the merged po (ToolError) or an entry cannot be
    encoded (UnicodeError), the entries are committed again in halves, so
    only the offending ones fail; an OSError (disk, permissions) concerns
    them all and fails them at once.
    """
    try:
        return commit(accepted), {}
    except OSError as err:
        return MergeResult(), {key: f"merge failed: {err}" for key in accepted}
    except (ToolError, UnicodeError) as err:
        if len(accepted) == 1:
            return MergeResult(), {key: f"merge failed: {err}" for key in accepted}
    items = list(accepted.items())
    merged, failed = MergeResult(), {}
    for half in (dict(items[:len(items) // 2]), dict(items[len(items) // 2:])):
        result, reasons = commit_bisecting(commit, half)
        merged.applied.extend(result.applied)
        merged.stale.extend(result.stale)
        failed.update(reasons)
    return merged, failed


def _run_batch(job: Job, backend: Backend, request: dict, commit: Commit, report: LangReport,
               failures: dict[str, Failure], known: list[dict]) -> list[str]:
    """Process one request; returns the keys to retry. Warnings are kept only
    for the attempt that gets merged; merged singular translations join `known`."""
    keys = [e["key"] for e in request["entries"]]
    try:
        reply = backend.call(Task("translate", TRANSLATE_INSTRUCTIONS, request, RESPONSE.json_schema()))
    except BackendError as err:
        failures.update({k: Failure([f"{BACKEND_REASON}{err}"]) for k in keys})
        return keys
    outcome = validate_response(request, reply, job.policy)
    if outcome.batch_error:
        failures.update({k: Failure([outcome.batch_error]) for k in keys})
        return keys
    msgids = {e["key"]: e["msgid"] for e in request["entries"]}
    report.ignored.extend(outcome.ignored)
    failures.update({k: Failure(why, outcome.rejected_forms[k]) for k, why in outcome.rejected.items()})
    failures.update({k: Failure(["missing from the response"]) for k in outcome.missing})
    accepted = dict(outcome.accepted)
    reviewed = review(job, backend, request, accepted)
    for key in reviewed:
        del accepted[key]
    failures.update(reviewed)
    retry = [*outcome.rejected, *outcome.missing, *reviewed]
    if accepted:
        merged, failed = commit_bisecting(commit, accepted)
        failures.update({k: Failure([why], accepted[k]) for k, why in failed.items()})
        retry.extend(failed)
        report.translated.extend(merged.applied)
        report.stale.extend(merged.stale)
        entries = {e["key"]: e for e in request["entries"]}
        for key in merged.applied:
            failures.pop(key, None)
            if entries[key]["msgid_plural"] is None:
                known.append({"key": key, "msgctxt": entries[key]["msgctxt"], "msgid": msgids[key],
                              "msgstr": accepted[key], "surface": surface(entries[key]["notes"])})
            if key in outcome.warnings:
                report.warnings[key] = {"msgid": msgids[key], "messages": outcome.warnings[key]}
            else:
                report.warnings.pop(key, None)
    return retry


def run_language(job: Job, backend: Backend, options: Options, commit: Commit) -> LangReport:
    """Translate every exported entry, retrying failures with feedback in smaller batches;
    each request carries earlier translations of related strings, and distinct
    strings of one surface that end up with the same translation are warned about."""
    report = LangReport(job.language.code, job.language.confidence, exported=len(job.export.entries))
    by_key = {e["key"]: e for e in job.export.entries}
    failures: dict[str, Failure] = {}
    known = list(job.export.known)
    pending, size = list(job.export.entries), options.batch_size
    for _ in range(options.retries + 1):
        if not pending:
            break
        retry: list[str] = []
        for batch in batches(pending, size, options.batch_chars):
            entries = [{**e, "feedback": failures[e["key"]].feedback() if e["key"] in failures else []}
                       for e in batch]
            request = {**job.base, "already_used": already_used(known, entries), "entries": entries}
            retry.extend(_run_batch(job, backend, request, commit, report, failures, known))
        pending, size = [by_key[k] for k in retry], max(1, size // 2)
    translated = set(report.translated)
    for key, messages in collisions(known).items():
        if key in translated:
            item = report.warnings.setdefault(key, {"msgid": by_key[key]["msgid"], "messages": []})
            item["messages"].extend(messages)
    for entry in pending:
        failure = failures.get(entry["key"], Failure([]))
        report.untranslated[entry["key"]] = failure.to_json(entry["msgid"])
    return report
