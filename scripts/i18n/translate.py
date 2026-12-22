#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.12"
# dependencies = ["polib>=1.2"]
# ///
"""Machine-translate po/<lang>.po: export → backend → validate → crash-safe merge.

    translate.py [--lang CODE]… [--all] [--config P] [--batch-size 40] [--batch-chars 12000]
                 [--retries 2] [--dry-run] [--export-dir D] [--import FILE] [--report P]
                 [--allow-bad-notes] [--no-review] [--review-chars 200000]
    translate.py review --lang CODE… [--config P] [--report P] [--review-chars 200000]
                 [--dry-run] [--export-dir D] [--allow-bad-notes] [--include-human]
    translate.py glossary --lang CODE [--config P]
    translate.py migrate-tags (--lang CODE… | --all)

After a language is translated, the entries this run translated are
reviewed in one request (split by note location past `--review-chars`); the
model proposes corrections, and those passing the same checks as a
translation are merged. A run that translated nothing reviews nothing.
`--no-review` skips that; `review` reviews the whole existing po files,
and `review --dry-run` only writes the review requests. Only machine
translations are reviewed: tagged `state=machine` with an `out` hash that
matches the current text. An edited entry, with its tag kept or removed, is
human: it is never retranslated, `review` skips it unless `--include-human`
(a correction merged into it makes it machine again), and the next write of
its po drops the stale tag. `migrate-tags` gives the tags written before
`out` existed their hash, trusting the current text; it needs no backend, is
idempotent, and should run before the first write after an upgrade.

A partly translated plural keeps the forms a person wrote and gets only the
missing ones. An entry marked fuzzy ("Needs editing" in Weblate) that holds
any text is left alone. Every command that writes po files refuses while
Weblate's pull request is open, unless --ignore-weblate.

Exit: 0 all done, 1 some entries left untranslated, 2 usage or configuration,
3 backend unavailable, or every request of the run failed on the backend (the
cause is printed on stderr). `review` exits 0 once every language is reviewed
(rejected corrections are only reported), 2 or 3 as above. The backend
config (`--config`, else $TILILIX_I18N_CONFIG, else
~/.config/tililix-i18n/translate.toml) is documented in i18nlib/config.py;
e.g. `reasoning_effort = "none"` under `[openai]` stops a reasoning model
from thinking before it answers, and `review_reasoning_effort = "low"` lets
it think during catalogue reviews only.
"""

import argparse
import json
import os
import sys
import time
import tomllib
from collections.abc import Callable, Mapping
from dataclasses import dataclass
from datetime import datetime, timezone
from pathlib import Path

from i18nlib.backends import Backend, BackendError, BackendUnavailable, Task, make_backend
from i18nlib.catalogue_review import (
    DEFAULT_MAX_CHARS, ReviewReport, review_catalogue, review_entries, review_parts, review_request,
)
from i18nlib.codes import CodeError, checked_code
from i18nlib.config import ConfigError, config_path, parse_config
from i18nlib.consistency import already_used
from i18nlib.export import Export, Target, batches, build_request, export, plural_forms_for
from i18nlib.glossary import CONTEXT, GlossaryEditError, glossary_entry, insert_targets, missing_terms
from i18nlib.languages import GLOSSARY_TERMS, Language, Languages, LanguagesError, parse_languages
from i18nlib.locks import file_lock, language_lock, lock_dir
from i18nlib.merge import MergeResult, apply_translations
from i18nlib.notes import NoteError, check_entries
from i18nlib.pipeline import Job, LangReport, Options, run_language
from i18nlib.plural import PluralError, PluralForms
from i18nlib.files import remove_stale_temps_of, write_atomically
from i18nlib.pofile import ToolError, commit_po, load_po, new_po, remove_stale_temps
from i18nlib.prompt import json_text
from i18nlib.references import ReferenceIndex, load_references
from i18nlib.schema import RESPONSE, RESPONSE_ID
from i18nlib.tags import fill_missing_out
from i18nlib.validate import Policy
from i18nlib.weblate import pending  # noqa: E402

ROOT = Path(__file__).resolve().parents[2]
LOCALE_ROOT = Path("/usr/share/locale")
OK, UNTRANSLATED, USAGE, UNAVAILABLE = 0, 1, 2, 3
IMPORT_CAP = 16 * 1024 * 1024


class Usage(Exception):
    """A usage or configuration problem: exit 2 before any request."""


@dataclass(frozen=True)
class Context:
    """The run's environment, injectable for tests."""

    root: Path
    env: Mapping[str, str]
    now: datetime
    locale_root: Path
    sleep: Callable[[float], None]
    pending: Callable[[], str | None] = pending

    @property
    def po_dir(self) -> Path:
        """`<root>/po`."""
        return self.root / "po"


def _code(value: str) -> str:
    """argparse type: a validated language code."""
    try:
        return checked_code(value)
    except CodeError as err:
        raise argparse.ArgumentTypeError(str(err)) from None


def _positive(value: str) -> int:
    """argparse type: an integer of at least 1."""
    number = int(value)
    if number < 1:
        raise argparse.ArgumentTypeError("must be at least 1")
    return number


def translate_parser() -> argparse.ArgumentParser:
    """Options of the main command."""
    parser = argparse.ArgumentParser(prog="translate.py", description=__doc__.splitlines()[0])
    parser.add_argument("--lang", type=_code, action="append", default=[], help="language code (repeatable)")
    parser.add_argument("--all", action="store_true", help="every language in po/languages.toml")
    parser.add_argument("--config", help="backend config (default $TILILIX_I18N_CONFIG or ~/.config/tililix-i18n/translate.toml)")
    parser.add_argument("--batch-size", type=_positive, default=40)
    parser.add_argument("--batch-chars", type=_positive, default=12000)
    parser.add_argument("--retries", type=int, choices=range(0, 10), default=2)
    parser.add_argument("--dry-run", action="store_true", help="write the requests, call no backend")
    parser.add_argument("--export-dir", help="dry-run output (default target/i18n/export)")
    parser.add_argument("--import", dest="import_file", help="merge a response file instead of calling the backend")
    parser.add_argument("--report", help="report path (default target/i18n/translate-report.json)")
    parser.add_argument("--allow-bad-notes", action="store_true", help="export even if the notes check fails")
    parser.add_argument("--no-review", action="store_true", help="skip the catalogue review after translating")
    parser.add_argument("--review-chars", type=_positive, default=DEFAULT_MAX_CHARS,
                        help="split a catalogue review past this many characters of entries")
    return parser


def review_parser() -> argparse.ArgumentParser:
    """Options of `translate.py review`."""
    parser = argparse.ArgumentParser(prog="translate.py review",
                                     description="Review existing translations; merge the corrections that pass.")
    parser.add_argument("--lang", type=_code, action="append", default=[], help="language code (repeatable)")
    parser.add_argument("--all", action="store_true", help="every language in po/languages.toml")
    parser.add_argument("--config")
    parser.add_argument("--report", help="report path (default target/i18n/review-report.json)")
    parser.add_argument("--review-chars", type=_positive, default=DEFAULT_MAX_CHARS)
    parser.add_argument("--dry-run", action="store_true", help="write the review requests, call no backend")
    parser.add_argument("--export-dir", help="dry-run output (default target/i18n/export)")
    parser.add_argument("--allow-bad-notes", action="store_true", help="review even if the notes check fails")
    parser.add_argument("--include-human", action="store_true",
                        help="also review human translations (edited or untagged; a merged correction "
                             "replaces the hand-written text)")
    return parser


def migrate_parser() -> argparse.ArgumentParser:
    """Options of `translate.py migrate-tags`."""
    parser = argparse.ArgumentParser(prog="translate.py migrate-tags",
                                     description="Give machine tags lacking `out` the hash of their current text.")
    parser.add_argument("--lang", type=_code, action="append", default=[], help="language code (repeatable)")
    parser.add_argument("--all", action="store_true", help="every language in po/languages.toml")
    return parser


def glossary_parser() -> argparse.ArgumentParser:
    """Options of `translate.py glossary`."""
    parser = argparse.ArgumentParser(prog="translate.py glossary",
                                     description="Fill missing glossary targets; never overwrites.")
    parser.add_argument("--lang", type=_code, required=True)
    parser.add_argument("--config")
    return parser


def add_guard_flag(parser: argparse.ArgumentParser) -> argparse.ArgumentParser:
    """`--ignore-weblate`, for every command that writes po files."""
    parser.add_argument("--ignore-weblate", action="store_true",
                        help="write even while Weblate's pull request is open (expect conflicts)")
    return parser


def refuse_pending(ctx: Context, args) -> None:
    """Usage error while Weblate's pull request is open, before any request is sent or po written."""
    if not args.ignore_weblate and (reason := ctx.pending()):
        raise Usage(reason)


def load_languages(ctx: Context) -> Languages:
    """Parsed `po/languages.toml`; Usage on any problem."""
    try:
        return parse_languages(tomllib.loads((ctx.po_dir / "languages.toml").read_text(encoding="utf-8")))
    except (OSError, tomllib.TOMLDecodeError, LanguagesError) as err:
        raise Usage(f"po/languages.toml: {err}") from None


def config_file(ctx: Context, cli_config: str | None) -> Path:
    """The backend config path; Usage when `--config` or `$TILILIX_I18N_CONFIG` names a missing file."""
    path = config_path(cli_config, ctx.env, Path(ctx.env.get("HOME", str(Path.home()))))
    if (cli_config or ctx.env.get("TILILIX_I18N_CONFIG")) and not path.is_file():
        raise Usage(f"{path}: no such config file")
    return path


def load_backend(ctx: Context, cli_config: str | None, required: bool = True) -> tuple[Backend | None, str]:
    """The configured backend and its tag label; `(None, "none")` when optional and the
    default config file is absent (an explicitly named one must exist)."""
    path = config_file(ctx, cli_config)
    if not required and not path.exists():
        return None, "none"
    try:
        config = parse_config(tomllib.loads(path.read_text(encoding="utf-8")))
        return make_backend(config, ctx.env, ctx.sleep), config.model_label
    except (OSError, tomllib.TOMLDecodeError, ConfigError) as err:
        raise Usage(f"{path}: {err}") from None


def check_notes(ctx: Context, allow_bad: bool) -> None:
    """Refuse to export from a catalogue whose notes fail the lint."""
    try:
        problems = check_entries(load_po(ctx.po_dir / "tililix.pot"))
    except OSError as err:
        raise Usage(f"po/tililix.pot: {err}") from None
    if problems and not allow_bad:
        shown = "\n  ".join(problems[:20])
        raise Usage(f"the notes check fails ({len(problems)} problems; --allow-bad-notes to export anyway):\n  {shown}")


def open_catalog(ctx: Context, lang: Language, write: bool):
    """Under the language lock: stale temps removed, the po created with msginit if
    missing (written only when `write`), and its plural forms parsed."""
    remove_stale_temps(ctx.po_dir, lang.code)
    path = ctx.po_dir / f"{lang.code}.po"
    try:
        if path.exists():
            po = load_po(path)
        else:
            po = new_po(ctx.po_dir / "tililix.pot", lang.code, lang.plural_forms)
            if write:
                commit_po(po, path)
        return path, po, plural_forms_for(po, lang)
    except PluralError as err:
        raise Usage(f"{lang.code}: Plural-Forms: {err} (set plural_forms in po/languages.toml)") from None
    except (OSError, ToolError) as err:
        raise Usage(f"{lang.code}: {err}") from None


def language_policy(langs: Languages, lang: Language, plural: PluralForms) -> Policy:
    """The validation settings of `lang`."""
    return Policy(lang.code, plural.nplurals, langs.do_not_translate, lang.glossary,
                  lang.strict_glossary, lang.max_length_ratio, langs.may_keep, lang.direction)


def review_job(ctx: Context, langs: Languages, lang: Language, po, plural: PluralForms, lenient: bool,
               include_human: bool = False, only: set[str] | None = None) -> Job:
    """The catalogue review of one language: its machine translations (every
    translation with `include_human`; with `only`, those request keys alone)
    and the trusted guidance."""
    try:
        exported = review_entries(po, plural, lenient, include_human, only)
    except NoteError as err:
        raise Usage(f"{lang.code}: {err}") from None
    base = build_request(lang, plural, style_guide(ctx), langs.do_not_translate, [])
    return Job(lang, language_policy(langs, lang, plural), base, exported)


def run_review(ctx: Context, langs: Languages, lang: Language, backend: Backend, model: str,
               max_chars: int, lenient: bool, include_human: bool = False,
               only: set[str] | None = None) -> ReviewReport:
    """Review `lang`'s po as it is now (with `only`, just those request keys)
    and merge the accepted corrections; call under the language lock."""
    po_path, po, plural = open_catalog(ctx, lang, write=True)
    job = review_job(ctx, langs, lang, po, plural, lenient, include_human, only)
    report = review_catalogue(job, backend, committer(ctx, po_path, job, model), max_chars)
    print(f"{lang.code}: review: {report.proposed} correction(s) proposed, {len(report.applied)} applied, "
          f"{len(report.rejected)} rejected" + (f", {len(report.errors)} request(s) failed" if report.errors else ""))
    for error in report.errors:
        print(f"{lang.code}: review {error}", file=sys.stderr)
    return report


def make_job(ctx: Context, langs: Languages, lang: Language, po, plural: PluralForms, lenient: bool) -> Job:
    """Export one language and bundle what its run needs (references, policy, request base)."""
    terms = [*GLOSSARY_TERMS, *(t for t, _ in lang.glossary)]
    index = ReferenceIndex(load_references(ctx.locale_root, lang.code, langs.reference_domains), terms)
    try:
        exported = export(po, plural, index, lenient)
    except NoteError as err:
        raise Usage(f"{lang.code}: {err}") from None
    base = build_request(lang, plural, style_guide(ctx), langs.do_not_translate, [])
    return Job(lang, language_policy(langs, lang, plural), base, exported)


def style_guide(ctx: Context) -> str:
    """`po/style-guide.md`, or empty before it exists."""
    path = ctx.po_dir / "style-guide.md"
    return path.read_text(encoding="utf-8") if path.exists() else ""


def committer(ctx: Context, path: Path, job: Job, model: str):
    """A commit callback merging accepted translations into a fresh read of the po, then committing it."""
    def commit(accepted: dict[str, list[str]]) -> MergeResult:
        """Called once per accepted batch; reading the po afresh keeps edits made since the export."""
        po = load_po(path)
        result = apply_translations(po, accepted, job.export.targets, model, ctx.now, job.language.plural_forms)
        if result.applied:
            commit_po(po, path)
        return result
    return commit


class Replay:
    """Answers the translate call with an imported response; reviews go to `backend`."""

    def __init__(self, response: dict, backend: Backend | None):
        """Keeps the imported reply and the optional backend for security reviews."""
        self.response, self.backend = response, backend

    def call(self, task: Task) -> dict:
        """The imported reply for translate tasks; the backend for reviews."""
        if task.name == "translate":
            return self.response
        if self.backend is None:
            raise BackendError("no backend configured")
        return self.backend.call(task)


def write_report(ctx: Context, target: str | None, model: str, reports: list[LangReport] | list[dict],
                 name: str = "translate-report.json") -> Path:
    """Replace the JSON report atomically (no secrets: keys, msgids, translations and reasons only).

    A rejected answer may hold a lone surrogate, which UTF-8 cannot encode; it
    is written as its JSON escape (`\\ud800`) so the report still parses.
    """
    path = Path(target) if target else ctx.root / "target" / "i18n" / name
    path.parent.mkdir(parents=True, exist_ok=True)
    languages = [r if isinstance(r, dict) else r.to_json() for r in reports]
    document = {"date": ctx.now.isoformat(), "model": model, "languages": languages}
    write_atomically(path, json_text(document, indent=1) + "\n")
    return path


def report_backend_failure(report: LangReport) -> None:
    """Say on stderr that every request for `report`'s language failed, and why."""
    reason = next(iter(report.untranslated.values()))["reasons"][-1]
    print(f"{report.code}: every request failed: {reason}", file=sys.stderr)


def summary(report: LangReport) -> str:
    """One stdout line per language."""
    return (f"{report.code}: {report.exported} exported, {len(report.translated)} translated, "
            f"{len(report.untranslated)} untranslated, {len(report.warnings)} with warnings"
            + (" (low confidence)" if report.confidence == "low" else ""))


def selected_languages(args, langs: Languages) -> list[Language]:
    """The languages `--lang`/`--all` select, all known to languages.toml."""
    codes = sorted(langs.langs) if args.all else args.lang
    if not codes:
        raise Usage("give --lang CODE or --all")
    unknown = [c for c in codes if c not in langs.langs]
    if unknown:
        raise Usage(f"not in po/languages.toml: {', '.join(unknown)}")
    return [langs.langs[c] for c in dict.fromkeys(codes)]


def dry_run(ctx: Context, args, langs: Languages, selected: list[Language]) -> int:
    """Write each language's requests under the export dir; no backend, no po change."""
    out_root = Path(args.export_dir) if args.export_dir else ctx.root / "target" / "i18n" / "export"
    reports = []
    for lang in selected:
        with language_lock(ctx.root, lang.code):
            _, po, plural = open_catalog(ctx, lang, write=False)
            job = make_job(ctx, langs, lang, po, plural, args.allow_bad_notes)
        out = out_root / lang.code
        out.mkdir(parents=True, exist_ok=True)
        for old in out.glob("batch-*.json"):
            old.unlink()
        parts = batches(job.export.entries, args.batch_size, args.batch_chars)
        for number, entries in enumerate(parts, 1):
            request = {**job.base, "already_used": already_used(job.export.known, entries), "entries": entries}
            (out / f"batch-{number:03d}.json").write_text(json.dumps(request, ensure_ascii=False, indent=1) + "\n",
                                                         encoding="utf-8")
        reports.append(LangReport(lang.code, lang.confidence, exported=len(job.export.entries)))
        print(f"{lang.code}: {len(job.export.entries)} entries in {len(parts)} batch(es) under {out}")
    write_report(ctx, args.report, "dry-run", reports)
    return OK


def import_response(ctx: Context, args, langs: Languages) -> int:
    """Validate and merge a response file through the same pipeline as a backend reply."""
    path = Path(args.import_file)
    try:
        with path.open("rb") as f:
            raw = f.read(IMPORT_CAP + 1)
        if len(raw) > IMPORT_CAP:
            raise Usage(f"{path}: larger than {IMPORT_CAP} bytes")
        response = json.loads(raw)
    except (OSError, ValueError, RecursionError) as err:  # ValueError covers bad JSON, digits, UTF-8
        raise Usage(f"{path}: not readable JSON ({type(err).__name__})") from None
    if errors := RESPONSE.errors(response):
        raise Usage(f"{path}: not a {RESPONSE_ID} document: {errors[:3]}")
    code = response["language"]
    if code not in langs.langs:
        raise Usage(f"{path}: language {code!r} is not in po/languages.toml")
    backend, model = load_backend(ctx, args.config, required=False)
    lang = langs.langs[code]
    with language_lock(ctx.root, code):
        po_path, po, plural = open_catalog(ctx, lang, write=True)
        job = make_job(ctx, langs, lang, po, plural, args.allow_bad_notes)
        size = max(1, len(job.export.entries))
        report = run_language(job, Replay(response, backend), Options(size, 1 << 62, 0),
                              committer(ctx, po_path, job, f"import/{model}"))
    print(summary(report))
    print(f"report: {write_report(ctx, args.report, f'import/{model}', [report])}")
    return UNTRANSLATED if report.untranslated else OK


def translate(ctx: Context, args, langs: Languages, selected: list[Language]) -> int:
    """Run every selected language; configuration errors surface before the first request."""
    backend, model = load_backend(ctx, args.config)
    options = Options(args.batch_size, args.batch_chars, args.retries)
    for lang in selected:  # configuration errors surface before any request
        with language_lock(ctx.root, lang.code):
            open_catalog(ctx, lang, write=True)
    reports: list[LangReport] = []
    try:
        for lang in selected:
            with language_lock(ctx.root, lang.code):
                po_path, po, plural = open_catalog(ctx, lang, write=True)
                job = make_job(ctx, langs, lang, po, plural, args.allow_bad_notes)
                reports.append(run_language(job, backend, options, committer(ctx, po_path, job, model)))
                print(summary(reports[-1]))
                # Only what this run translated: the rest was reviewed when it came in.
                if not args.no_review and reports[-1].translated:
                    reports[-1].review = run_review(ctx, langs, lang, backend, model, args.review_chars,
                                                    args.allow_bad_notes,
                                                    only=set(reports[-1].translated)).to_json()
    except BackendUnavailable as err:
        print(f"backend unavailable: {err}", file=sys.stderr)
        write_report(ctx, args.report, model, reports)
        return UNAVAILABLE
    for report in reports:
        if report.backend_failed:
            report_backend_failure(report)
    print(f"report: {write_report(ctx, args.report, model, reports)}")
    attempted = [r for r in reports if r.exported]
    if attempted and all(r.backend_failed for r in attempted):
        return UNAVAILABLE
    return UNTRANSLATED if any(r.untranslated for r in reports) else OK


def review_command(ctx: Context, argv: list[str]) -> int:
    """`translate.py review`: review the existing po of each selected language."""
    args = add_guard_flag(review_parser()).parse_args(argv)
    if not args.dry_run:
        refuse_pending(ctx, args)
    langs = load_languages(ctx)
    check_notes(ctx, args.allow_bad_notes)
    selected = selected_languages(args, langs)
    if args.dry_run:
        out_root = Path(args.export_dir) if args.export_dir else ctx.root / "target" / "i18n" / "export"
        for lang in selected:
            with language_lock(ctx.root, lang.code):
                _, po, plural = open_catalog(ctx, lang, write=False)
                job = review_job(ctx, langs, lang, po, plural, args.allow_bad_notes, args.include_human)
            out = out_root / lang.code
            out.mkdir(parents=True, exist_ok=True)
            for old in out.glob("review-*.json"):
                old.unlink()
            parts = review_parts(job.export.entries, args.review_chars)
            for number, part in enumerate(parts, 1):
                text = json.dumps(review_request(job.base, part), ensure_ascii=False, indent=1) + "\n"
                (out / f"review-{number:03d}.json").write_text(text, encoding="utf-8")
            print(f"{lang.code}: {len(job.export.entries)} entries in {len(parts)} review request(s) under {out}")
        return OK
    backend, model = load_backend(ctx, args.config)
    reviews: list[dict] = []
    try:
        for lang in selected:
            with language_lock(ctx.root, lang.code):
                report = run_review(ctx, langs, lang, backend, model, args.review_chars, args.allow_bad_notes,
                                    args.include_human)
            reviews.append({"code": lang.code, "review": report.to_json(), "failed": report.failed})
    except BackendUnavailable as err:
        print(f"backend unavailable: {err}", file=sys.stderr)
        write_report(ctx, args.report, model, reviews, "review-report.json")
        return UNAVAILABLE
    print(f"report: {write_report(ctx, args.report, model, reviews, 'review-report.json')}")
    return UNAVAILABLE if reviews and all(r["failed"] for r in reviews) else OK


def fill_glossary(ctx: Context, argv: list[str]) -> int:
    """`translate.py glossary`: ask the backend for missing targets, references attached as suggestions."""
    args = glossary_parser().parse_args(argv)
    config_file(ctx, args.config)
    langs = load_languages(ctx)
    if args.lang not in langs.langs:
        raise Usage(f"not in po/languages.toml: {args.lang}")
    lang = langs.langs[args.lang]
    terms = missing_terms(GLOSSARY_TERMS, lang.glossary)
    if not terms:
        print(f"{lang.code}: glossary complete")
        return OK
    index = ReferenceIndex(load_references(ctx.locale_root, lang.code, langs.reference_domains), terms)
    backend, _ = load_backend(ctx, args.config)
    with language_lock(ctx.root, lang.code):
        _, po, plural = open_catalog(ctx, lang, write=False)
    entries = [glossary_entry(t, index) for t in terms]
    job = Job(lang, Policy(lang.code, plural.nplurals, langs.do_not_translate, direction=lang.direction,
                           glossary_targets=True),
              build_request(lang, plural, style_guide(ctx), langs.do_not_translate, []),
              _glossary_export(entries))
    by_key = {e["key"]: e["msgid"] for e in entries}
    found: dict[str, str] = {}

    def collect(accepted):
        """Record accepted glossary targets instead of writing a po."""
        found.update({by_key[k]: forms[0] for k, forms in accepted.items()})
        return MergeResult(applied=list(accepted))
    try:
        report = run_language(job, backend, Options(), collect)
    except BackendUnavailable as err:
        print(f"backend unavailable: {err}", file=sys.stderr)
        return UNAVAILABLE
    if found:
        with file_lock(lock_dir(ctx.root) / "languages.lock"):
            toml_path = ctx.po_dir / "languages.toml"
            remove_stale_temps_of(toml_path)
            try:
                write_atomically(toml_path, insert_targets(toml_path.read_text(encoding="utf-8"), lang.code, found))
            except (OSError, GlossaryEditError) as err:
                raise Usage(f"po/languages.toml: {err}") from None
    for item in report.untranslated.values():
        why = "; ".join(item["reasons"]) or "no reason recorded"
        print(f"{lang.code}: glossary term {item['msgid']!r} not filled: {why}", file=sys.stderr)
    print(f"{lang.code}: {len(found)} glossary target(s) filled, {len(report.untranslated)} left")
    if report.backend_failed:
        report_backend_failure(report)
        return UNAVAILABLE
    return UNTRANSLATED if report.untranslated else OK


def migrate_tags(ctx: Context, argv: list[str]) -> int:
    """`translate.py migrate-tags`: add `out` to the legacy machine tags of each selected po.

    Offline and idempotent; rewrites a po only when a tag changed, and leaves PO-Revision-Date alone.
    """
    args = add_guard_flag(migrate_parser()).parse_args(argv)
    refuse_pending(ctx, args)
    selected = selected_languages(args, load_languages(ctx))
    for lang in selected:
        with language_lock(ctx.root, lang.code):
            path, po, _ = open_catalog(ctx, lang, write=False)
            filled, skipped = fill_missing_out(po)
            if filled:
                try:
                    commit_po(po, path)
                except (OSError, ToolError) as err:
                    raise Usage(f"{lang.code}: {err}") from None
        print(f"{lang.code}: {filled} tag(s) given out, {skipped} left without (fuzzy, obsolete or incomplete)")
    return OK


def _glossary_export(entries: list[dict]) -> Export:
    """Merge targets for glossary entries (they never reach a po)."""
    return Export(entries, {e["key"]: Target(e["key"], CONTEXT, e["msgid"], None, "") for e in entries})


def main(argv: list[str] | None = None, *, root: Path = ROOT, env: Mapping[str, str] | None = None,
         now: datetime | None = None, locale_root: Path = LOCALE_ROOT,
         sleep: Callable[[float], None] = time.sleep,
         pending: Callable[[], str | None] = pending) -> int:
    """Entry point; returns the exit code. Keyword arguments exist for tests."""
    argv = sys.argv[1:] if argv is None else argv
    ctx = Context(root, os.environ if env is None else env, now or datetime.now(timezone.utc), locale_root, sleep, pending)
    try:
        if argv[:1] == ["glossary"]:
            return fill_glossary(ctx, argv[1:])
        if argv[:1] == ["migrate-tags"]:
            return migrate_tags(ctx, argv[1:])
        if argv[:1] == ["review"]:
            return review_command(ctx, argv[1:])
        args = add_guard_flag(translate_parser()).parse_args(argv)
        if not args.dry_run:
            refuse_pending(ctx, args)
        langs = load_languages(ctx)
        check_notes(ctx, args.allow_bad_notes)
        if args.import_file:
            return import_response(ctx, args, langs)
        selected = selected_languages(args, langs)
        if args.dry_run:
            return dry_run(ctx, args, langs, selected)
        return translate(ctx, args, langs, selected)
    except Usage as err:
        print(f"translate.py: {err}", file=sys.stderr)
        return USAGE
    except SystemExit as exit_:
        return USAGE if exit_.code else OK


if __name__ == "__main__":
    sys.exit(main())
