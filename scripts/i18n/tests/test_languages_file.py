"""po/languages.toml declares the 44 shipped languages completely and usably."""

import os
import re
import subprocess
import tomllib
from pathlib import Path

import pytest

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
