"""One language's run: batches → backend → validation → security review → merge.

Effects enter only through the `backend` and `commit` arguments, so the
retry, feedback and reporting logic is tested with in-process stubs.
"""

from collections.abc import Callable
from dataclasses import dataclass, field

from .backends import Backend, BackendError, Task
from .export import Export, batches
from .languages import Language
from .merge import MergeResult
from .pofile import ToolError
from .prompt import REVIEW_INSTRUCTIONS, TRANSLATE_INSTRUCTIONS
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
    """Per-language results; keys are request keys, never secrets."""

    code: str
    confidence: str
    exported: int = 0
    translated: list[str] = field(default_factory=list)
    untranslated: dict[str, dict] = field(default_factory=dict)
    warnings: dict[str, dict] = field(default_factory=dict)
    ignored: list[str] = field(default_factory=list)
    stale: list[str] = field(default_factory=list)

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


def review(job: Job, backend: Backend | None, request: dict, accepted: dict[str, list[str]]) -> dict[str, str]:
    """Back-translation check of accepted `security` entries; returns rejected key → reason.

    Anything short of a "same" verdict keeps the entry English.
    """
    entries = [e for e in request["entries"] if e["key"] in accepted and "security" in entry_flags(e)]
    if not entries:
        return {}
    keys = [e["key"] for e in entries]
    if backend is None:
        return dict.fromkeys(keys, "security review needs a configured backend")
    payload = {
        "schema": REVIEW_REQUEST_ID,
        "language": {"code": job.language.code, "name": job.language.name},
        "entries": [{"key": e["key"], "msgid": e["msgid"], "msgid_plural": e["msgid_plural"],
                     "msgstr": accepted[e["key"]], "notes": e["notes"]} for e in entries],
    }
    try:
        reply = backend.call(Task("review", REVIEW_INSTRUCTIONS, payload, REVIEW_RESPONSE.json_schema()))
    except BackendError as err:
        return dict.fromkeys(keys, f"security review failed: {err}")
    if REVIEW_RESPONSE.errors(reply) or reply["language"] != job.language.code:
        return dict.fromkeys(keys, "security review reply invalid")
    verdicts: dict[str, list[str]] = {}
    for item in reply["reviews"]:
        verdicts.setdefault(item["key"], []).append(item["verdict"])
    return {k: f"security review: {verdicts.get(k, ['missing'])}" for k in keys if verdicts.get(k) != ["same"]}


def _run_batch(job: Job, backend: Backend, request: dict, commit: Commit, report: LangReport,
               reasons: dict[str, list[str]]) -> list[str]:
    """Process one request; returns the keys to retry."""
    keys = [e["key"] for e in request["entries"]]
    try:
        reply = backend.call(Task("translate", TRANSLATE_INSTRUCTIONS, request, RESPONSE.json_schema()))
    except BackendError as err:
        reasons.update(dict.fromkeys(keys, [f"{BACKEND_REASON}{err}"]))
        return keys
    outcome = validate_response(request, reply, job.policy)
    if outcome.batch_error:
        reasons.update(dict.fromkeys(keys, [outcome.batch_error]))
        return keys
    msgids = {e["key"]: e["msgid"] for e in request["entries"]}
    report.ignored.extend(outcome.ignored)
    for key, messages in outcome.warnings.items():
        report.warnings[key] = {"msgid": msgids[key], "messages": messages}
    reasons.update(outcome.rejected)
    reasons.update(dict.fromkeys(outcome.missing, ["missing from the response"]))
    accepted = dict(outcome.accepted)
    for key, why in review(job, backend, request, accepted).items():
        del accepted[key]
        report.untranslated[key] = {"msgid": msgids[key], "reasons": [why]}
    retry = [*outcome.rejected, *outcome.missing]
    if accepted:
        try:
            merged = commit(accepted)
        except (ToolError, OSError) as err:
            reasons.update(dict.fromkeys(accepted, [f"merge failed: {err}"]))
            return retry + list(accepted)
        report.translated.extend(merged.applied)
        report.stale.extend(merged.stale)
    return retry


def run_language(job: Job, backend: Backend, options: Options, commit: Commit) -> LangReport:
    """Translate every exported entry, retrying failures with feedback in smaller batches."""
    report = LangReport(job.language.code, job.language.confidence, exported=len(job.export.entries))
    by_key = {e["key"]: e for e in job.export.entries}
    reasons: dict[str, list[str]] = {}
    pending, size = list(job.export.entries), options.batch_size
    for _ in range(options.retries + 1):
        if not pending:
            break
        retry: list[str] = []
        for batch in batches(pending, size, options.batch_chars):
            entries = [{**e, "feedback": reasons.get(e["key"], [])} for e in batch]
            retry.extend(_run_batch(job, backend, {**job.base, "entries": entries}, commit, report, reasons))
        pending, size = [by_key[k] for k in retry], max(1, size // 2)
    for entry in pending:
        report.untranslated[entry["key"]] = {"msgid": entry["msgid"], "reasons": reasons.get(entry["key"], [])}
    return report
