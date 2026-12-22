"""Validation of model output before anything reaches a po file (pure).

Rejected entries are retried with the reasons fed back; warnings are only
reported. Everything here works on the request dict that was sent, so the
checks see exactly what the model saw.
"""

import re
from collections import Counter
from dataclasses import dataclass, field

from .markup import markup_tags
from .placeholders import names_of, scan, strip_placeholders
from .schema import RESPONSE
from .typography import normalise
from .textrules import (
    control_problems, foreign_words, grapheme_len, has_term, has_word, keeps_word, latin_words, markup_hints,
    mnemonic_count, other_script_runs, remove_words, script_share, source_has_term, term_target_problems,
    unsafe_tokens,
)

# Semicolons and list commas of other scripts a model uses instead of ";".
KEYWORD_LOOKALIKES = "؛；、،"
# Below this many source characters the length ratio says nothing: "Lime" → "Vert citron".
RATIO_MIN_SOURCE = 15


@dataclass(frozen=True)
class Policy:
    """Per-language validation settings (from `languages.toml` and the po header);
    `may_keep` names pass the script check without being required, an `rtl`
    direction lets a form hold a few direction marks, and `glossary_targets`
    holds every form to a short term (`translate.py glossary`)."""

    code: str
    nplurals: int
    do_not_translate: tuple[str, ...] = ()
    glossary: tuple[tuple[str, str], ...] = ()
    strict_glossary: bool = False
    max_length_ratio: float = 2.0
    may_keep: tuple[str, ...] = ()
    direction: str = "ltr"
    glossary_targets: bool = False


@dataclass
class Outcome:
    """What one response did for each requested key; `rejected` holds the reasons
    and `rejected_forms` the answer that was turned down."""

    accepted: dict[str, list[str]] = field(default_factory=dict)
    rejected: dict[str, list[str]] = field(default_factory=dict)
    rejected_forms: dict[str, list[str]] = field(default_factory=dict)
    missing: list[str] = field(default_factory=list)
    ignored: list[str] = field(default_factory=list)
    warnings: dict[str, list[str]] = field(default_factory=dict)
    batch_error: str | None = None


def entry_flags(entry: dict) -> set[str]:
    """Union of the flags of every note on a request entry."""
    return {flag for note in entry["notes"] for flag in note["flags"]}


def script_problems(code: str, form: str, source: str, names: tuple[str, ...]) -> list[str]:
    """A translation mostly outside the language's script, or one into a
    non-Latin-script language with Latin words that are neither names nor code
    copied from the source, nor the protected `names` (an English leak such as "mosaic")."""
    problems = []
    if leaked := foreign_words(code, form, source, names):
        problems.append(f"Latin-script words that are not names or code from the source: {leaked}")
    copied = latin_words(strip_placeholders(source)) | {w.casefold() for w in names}
    prose = strip_placeholders(form)
    native = re.sub(r"[A-Za-z]+", lambda m: " " if m.group().casefold() in copied else m.group(), prose)
    share = script_share(code, remove_words(native, names))
    if share is not None and share < 0.5:
        problems.append(f"mostly not in the {code} script (wrong language?)")
    return problems


def keyword_problems(form: str) -> list[str]:
    """A `semicolon-list` form: ASCII `;` only (desktop files split on nothing
    else), every item non-empty and distinct, a final `;`."""
    if separators := list(dict.fromkeys(c for c in form if c in KEYWORD_LOOKALIKES)):
        return [f"keywords must be separated by ASCII ';' only, not {separators}"]
    items = form[:-1].split(";")
    if not form.endswith(";") or any(not item.strip() for item in items):
        return ["must be ';'-separated items ending with ';'"]
    seen: set[str] = set()
    duplicates = [i for i in (item.strip().casefold() for item in items) if i in seen or seen.add(i)]
    return [f"duplicate keywords {list(dict.fromkeys(duplicates))}"] if duplicates else []


def structure_errors(entry: dict, forms: list[str], policy: Policy) -> list[str]:
    """What would break the interface or mislead the user, whoever wrote the text: placeholders, mnemonics,
    markup, added links or commands, keyword-list syntax and invisible characters. Empty forms are skipped."""
    msgid, plural = entry["msgid"], entry["msgid_plural"]
    expected = 1 if plural is None else policy.nplurals
    if len(forms) != expected:
        return [f"expected {expected} form(s), got {len(forms)}"]
    flags = entry_flags(entry)
    allowed = names_of(msgid, plural)
    sources = msgid + ("\n" + plural if plural else "")
    slots = entry["plural_slots"] or []
    errors: list[str] = []
    for index, form in enumerate(forms):
        source = msgid if index == 0 or plural is None else plural
        err = errors.append
        if not form.strip():
            continue
        found = scan(form)
        if found.stray:
            err(f"form {index}: lone brace, positional or format-spec placeholder {list(found.stray)}")
        names = set(found.names)
        if unknown := names - allowed:
            err(f"form {index}: placeholders not in the source: {sorted(unknown)}")
        if plural is None:
            if missing := allowed - names:
                err(f"form {index}: missing placeholders {sorted(missing)}")
        else:
            if missing := (allowed - {"n"}) - names:
                err(f"form {index}: missing placeholders {sorted(missing)}")
            samples = slots[index]["sample_n"] if index < len(slots) else []
            if "n" in allowed and "n" not in names and len(samples) > 1:
                err(f"form {index}: missing {{n}} (slot covers n = {samples})")
        if "mnemonic" in flags:
            if mnemonic_count(form) != 1:
                err(f"form {index}: needs exactly one '_' mnemonic")
        elif form.count("_") > max(msgid.count("_"), (plural or "").count("_")):
            err(f"form {index}: adds '_' (GTK would make it a mnemonic)")
        if "markup" in flags:
            tags = markup_tags(form)
            if tags is None:
                err(f"form {index}: markup is not well-formed")
            elif tags != markup_tags(source):
                err(f"form {index}: markup tags or attributes differ from the source")
        elif extra := markup_hints(form) - markup_hints(sources):
            err(f"form {index}: adds markup {sorted(extra)}")
        if extra := unsafe_tokens(form) - unsafe_tokens(sources):
            err(f"form {index}: adds {', '.join(sorted(extra))}")
        if "semicolon-list" in flags:
            errors.extend(f"form {index}: {p}" for p in keyword_problems(form))
        errors.extend(f"form {index}: {p}" for p in control_problems(form, source, policy.direction == "rtl"))
    return errors


def check_forms(entry: dict, forms: list[str], policy: Policy) -> tuple[list[str], list[str]]:
    """(errors, warnings) for one entry's proposed msgstr forms: `structure_errors` plus the pipeline's style rules."""
    msgid, plural = entry["msgid"], entry["msgid_plural"]
    errors = structure_errors(entry, forms, policy)
    if len(forms) != (1 if plural is None else policy.nplurals):
        return errors, []
    flags = entry_flags(entry)
    sources = msgid + ("\n" + plural if plural else "")
    limits = [n["max_chars"] for n in entry["notes"] if n["max_chars"] is not None]
    warnings: list[str] = []
    for index, form in enumerate(forms):
        source = msgid if index == 0 or plural is None else plural
        err = errors.append
        if not form.strip():
            err(f"form {index}: empty")
            continue
        if runs := other_script_runs(policy.code, strip_placeholders(form)):
            err(f"form {index}: letters from another script: {runs}")
        if "semicolon-list" not in flags:
            problems = script_problems(policy.code, form, sources, policy.do_not_translate + policy.may_keep)
            errors.extend(f"form {index}: {p}" for p in problems)
        if policy.glossary_targets:
            errors.extend(f"form {index}: {p}" for p in term_target_problems(form))
        if limits and (length := grapheme_len(form)) > (limit := min(limits)):
            err(f"form {index}: {length} chars, note allows at most {limit}: shorten by at least {length - limit}")
        if len(form) > max(len(source) * 10, len(source) + 200):
            err(f"form {index}: far longer than the source")
        for word in policy.do_not_translate:
            if has_word(sources, word) and not keeps_word(form, word):
                err(f"form {index}: must keep {word!r} untranslated")
        for term, target in policy.glossary:
            if target and source_has_term(source, term) and not has_term(form, target):
                message = f"form {index}: glossary: {term!r} should be {target!r}"
                (errors if policy.strict_glossary else warnings).append(message)
        if len(source) >= RATIO_MIN_SOURCE and len(form) > policy.max_length_ratio * len(source):
            warnings.append(f"form {index}: {len(form)}/{len(source)} chars over ratio {policy.max_length_ratio}")
        if "…" in source and "…" not in form:
            warnings.append(f"form {index}: ellipsis '…' dropped")
        if form == source:
            warnings.append(f"form {index}: identical to the source")
    return errors, warnings


def typeset(entry: dict, forms: list[str], code: str) -> list[str]:
    """`forms` with the language's typography applied; keyword lists stay as given."""
    if "semicolon-list" in entry_flags(entry):
        return forms
    source = entry["msgid"] + "\n" + (entry["msgid_plural"] or "")
    return [normalise(code, form, source) for form in forms]


def validate_response(request: dict, response, policy: Policy) -> Outcome:
    """Sort every requested key into accepted, rejected or missing; forms are
    typeset first, so the checks see (and the merge writes) the final text."""
    outcome = Outcome()
    if errors := RESPONSE.errors(response):
        outcome.batch_error = "response does not match the schema: " + "; ".join(errors[:5])
        return outcome
    if response["language"] != request["language"]["code"]:
        outcome.batch_error = f"response language {response['language']!r} != {request['language']['code']!r}"
        return outcome
    wanted = {entry["key"]: entry for entry in request["entries"]}
    counts = Counter(t["key"] for t in response["translations"])
    outcome.ignored = sorted(k for k, c in counts.items() if k not in wanted or c > 1)
    forms_by_key = {t["key"]: t["msgstr"] for t in response["translations"] if counts[t["key"]] == 1}
    for key, entry in wanted.items():
        if key not in forms_by_key:
            outcome.missing.append(key)
            continue
        forms = forms_by_key[key] = typeset(entry, forms_by_key[key], policy.code)
        errors, warnings = check_forms(entry, forms, policy)
        if warnings:
            outcome.warnings[key] = warnings
        if errors:
            outcome.rejected[key] = errors
            outcome.rejected_forms[key] = forms
        else:
            outcome.accepted[key] = forms
    return outcome
