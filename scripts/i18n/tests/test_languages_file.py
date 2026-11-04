"""po/languages.toml declares the 44 shipped languages completely and usably."""

import os
import re
import subprocess
import tomllib
from pathlib import Path

import pytest

from i18nlib.languages import parse_languages
from i18nlib.validate import check_forms

ROOT = Path(__file__).resolve().parents[3]
LANGUAGES = ROOT / "po" / "languages.toml"
CODES = sorted(
    "ar bg ca cs da de el en_GB eo es et eu fi fr gl he hi hr hu id is it ja ka ko lt mr nb ne nl "
    "oc pl pt pt_BR ro ru sr sv ta tr uk vi zh_CN zh_TW".split()
)
POT = (
    'msgid ""\nmsgstr ""\n"Content-Type: text/plain; charset=UTF-8\\n"\n'
    '"Plural-Forms: nplurals=INTEGER; plural=EXPRESSION;\\n"\n\n'
    'msgid "{n} tab"\nmsgid_plural "{n} tabs"\nmsgstr[0] ""\nmsgstr[1] ""\n'
)


def _languages():
    with LANGUAGES.open("rb") as f:
        return tomllib.load(f)["lang"]


def test_ships_exactly_the_44_languages():
    assert sorted(_languages()) == CODES


@pytest.mark.parametrize("code", CODES)
def test_entry_is_complete(code):
    entry = _languages()[code]
    assert entry["name"] and entry["notes"]
    assert entry["formality"] in {"formal", "informal", "impersonal", "neutral"}
    assert entry["confidence"] in {"normal", "low"}
    assert entry["direction"] == ("rtl" if code in {"ar", "he"} else "ltr")


@pytest.mark.parametrize("code", CODES)
def test_plural_forms_resolve(code, tmp_path):
    """Without an override, msginit must produce real Plural-Forms (gettext 1.0 leaves 13 codes blank)."""
    override = _languages()[code].get("plural_forms")
    if override:
        assert re.fullmatch(r"nplurals=[1-6]; plural=.+;", override), override
        return
    pot = tmp_path / "t.pot"
    pot.write_text(POT, encoding="utf-8")
    out = subprocess.run(
        ["msginit", "--no-translator", "-l", code, "-i", str(pot), "-o", "-"],
        capture_output=True, text=True, check=True, env={**os.environ, "LC_ALL": "C"},
    ).stdout
    header = re.search(r"Plural-Forms: ([^\\]*)\\n", out)
    assert header and "INTEGER" not in header.group(1), f"{code}: msginit gives no Plural-Forms; set plural_forms"


NERD_NOTE = ("Translators: [label] Font dialog › Font list › Badge after a font's name. Keep “Nerd” as written: "
             "short for Nerd Fonts, a project that adds icons to fonts. Max 12 chars.")
RETINA_NOTE = ("Translators: [option] Font dialog › Weight lists. Font weight 450, named after Fira Code's face for "
               "high-density screens. Keep it as written unless your language has a usual term for it. Max 20 chars.")


def _shipped_policy(code):
    """The validation policy translate.py builds for `code` from the shipped file (singular entries only)."""
    import translate
    from types import SimpleNamespace

    with LANGUAGES.open("rb") as f:
        langs = parse_languages(tomllib.load(f))
    return translate.language_policy(langs, langs.langs[code], SimpleNamespace(nplurals=1))


def _check_shipped(code, msgid, note, form):
    """check_forms for one answer under the shipped policy of `code`."""
    from rule_fixtures import Fixture

    return check_forms(Fixture("t", code, msgid, note, []).entry(), [form], _shipped_policy(code))


@pytest.mark.parametrize("code", ["ja", "ar", "ru", "zh_CN"])
@pytest.mark.parametrize("msgid, note", [("Nerd", NERD_NOTE), ("Retina", RETINA_NOTE)])
def test_font_project_names_kept_as_written_pass_with_a_warning(code, msgid, note):
    assert _check_shipped(code, msgid, note, msgid) == ([], ["form 0: identical to the source"])


def test_retina_may_take_the_languages_own_term():
    assert _check_shipped("ja", "Retina", RETINA_NOTE, "レティナ") == ([], [])


def test_nerd_must_stay_as_written():
    errors, _ = _check_shipped("ja", "Nerd", NERD_NOTE, "ナード")
    assert errors == ["form 0: must keep 'Nerd' untranslated"]


@pytest.mark.parametrize("code, msgid, form, leaked", [
    ("ja", "Close", "Close", ["Close"]),
    ("ar", "Retina", "Retinaها", ["Retina"]),
])
def test_other_untranslated_or_glued_words_still_leak(code, msgid, form, leaked):
    errors, _ = _check_shipped(code, msgid, RETINA_NOTE, form)
    assert f"form 0: Latin-script words that are not names or code from the source: {leaked}" in errors


def test_typeset_languages_leave_no_break_spaces_to_the_typesetter():
    from i18nlib.typography import RULES

    for code in RULES:
        notes = _languages()[code]["notes"]
        assert "plain space" in notes and " " not in notes and " " not in notes, code
