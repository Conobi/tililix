"""`po/languages.toml`: per-language prompt settings, validated strictly."""

from dataclasses import dataclass

from .codes import CodeError, checked_code, checked_domain
from .schema import FORMALITIES

GLOSSARY_TERMS = (
    "pane", "tab", "window", "split", "profile", "colour scheme", "shader", "scrollback",
    "session", "context colour", "bell", "notification", "clipboard", "paste", "preferences",
    "shortcut",
)
_DEFAULT_KEYS = {"reference_domains", "max_length_ratio", "do_not_translate", "may_keep"}
_REQUIRED = {"name", "formality", "confidence", "direction"}
_OPTIONAL = {"plural_forms", "max_length_ratio", "strict_glossary", "notes", "glossary"}


class LanguagesError(ValueError):
    """`languages.toml` is malformed."""


@dataclass(frozen=True)
class Language:
    """One `[lang.<code>]` table, defaults applied."""

    code: str
    name: str
    formality: str
    confidence: str
    direction: str
    plural_forms: str
    max_length_ratio: float
    strict_glossary: bool
    notes: str
    glossary: tuple[tuple[str, str], ...]


@dataclass(frozen=True)
class Languages:
    """The whole file: shared defaults and every language by code.

    `do_not_translate` names must stay as written; `may_keep` names may stay
    in Latin script or take a language's own term, so the validator accepts
    them without requiring them.
    """

    reference_domains: tuple[str, ...]
    do_not_translate: tuple[str, ...]
    langs: dict[str, Language]
    may_keep: tuple[str, ...] = ()


def _expect(value, kind, where: str):
    """`value` if it has type `kind` (a bool is not an int or float here)."""
    if not isinstance(value, kind) or (isinstance(value, bool) and kind is not bool):
        raise LanguagesError(f"{where}: expected {kind.__name__}")
    return value


def _strings(value, where: str) -> tuple[str, ...]:
    """A list of strings as a tuple."""
    _expect(value, list, where)
    return tuple(_expect(item, str, f"{where}[]") for item in value)


def _ratio(value, where: str) -> float:
    """A positive number as float."""
    if isinstance(value, bool) or not isinstance(value, (int, float)) or value <= 0:
        raise LanguagesError(f"{where}: expected a positive number")
    return float(value)


def _choice(value, choices, where: str) -> str:
    """`value` if it is one of `choices`."""
    if value not in choices:
        raise LanguagesError(f"{where}: expected one of {list(choices)}")
    return value


def parse_languages(data: dict) -> Languages:
    """Validate a decoded `languages.toml`; raises LanguagesError on the first problem."""
    unknown = set(data) - {"defaults", "lang"}
    if unknown:
        raise LanguagesError(f"unknown top-level keys: {sorted(unknown)}")
    defaults = _expect(data.get("defaults", {}), dict, "defaults")
    if extra := set(defaults) - _DEFAULT_KEYS:
        raise LanguagesError(f"defaults: unknown keys {sorted(extra)}")
    ratio = _ratio(defaults.get("max_length_ratio", 2.0), "defaults.max_length_ratio")
    langs = {}
    for code, table in _expect(data.get("lang", {}), dict, "lang").items():
        try:
            checked_code(code)
        except CodeError as err:
            raise LanguagesError(str(err)) from None
        where = f"lang.{code}"
        _expect(table, dict, where)
        if missing := _REQUIRED - set(table):
            raise LanguagesError(f"{where}: missing {sorted(missing)}")
        if extra := set(table) - _REQUIRED - _OPTIONAL:
            raise LanguagesError(f"{where}: unknown keys {sorted(extra)}")
        glossary = _expect(table.get("glossary", {}), dict, f"{where}.glossary")
        langs[code] = Language(
            code=code,
            name=_expect(table["name"], str, f"{where}.name"),
            formality=_choice(table["formality"], FORMALITIES, f"{where}.formality"),
            confidence=_choice(table["confidence"], ("normal", "low"), f"{where}.confidence"),
            direction=_choice(table["direction"], ("ltr", "rtl"), f"{where}.direction"),
            plural_forms=_expect(table.get("plural_forms", ""), str, f"{where}.plural_forms"),
            max_length_ratio=_ratio(table.get("max_length_ratio", ratio), f"{where}.max_length_ratio"),
            strict_glossary=_expect(table.get("strict_glossary", False), bool, f"{where}.strict_glossary"),
            notes=_expect(table.get("notes", ""), str, f"{where}.notes"),
            glossary=tuple(
                (term, _expect(target, str, f"{where}.glossary.{term}")) for term, target in glossary.items()
            ),
        )
    domains = _strings(defaults.get("reference_domains", []), "defaults.reference_domains")
    try:
        domains = tuple(checked_domain(d) for d in domains)
    except CodeError as err:
        raise LanguagesError(f"defaults.reference_domains: {err}") from None
    return Languages(
        reference_domains=domains,
        do_not_translate=_strings(defaults.get("do_not_translate", []), "defaults.do_not_translate"),
        langs=langs,
        may_keep=_strings(defaults.get("may_keep", []), "defaults.may_keep"),
    )
