"""Locale selection and catalogue access for UI tests of translated instances.

The wrappers export LC_ALL=C.UTF-8 and unset LANGUAGE; `locale_env` removes
LC_ALL and LC_MESSAGES for the instance (a None value in
TililixApp.extra_env) so that LANG decides the locale.
"""

import gettext
import json
import os
import subprocess
from pathlib import Path

import pytest

ROOT = Path(__file__).resolve().parents[3]
# Where scripts/i18n/pseudo.py writes it: Cargo's target dir, `$CARGO_TARGET_DIR` else `<repo>/target`.
PSEUDO_INFO = Path(os.environ.get("CARGO_TARGET_DIR", ROOT / "target")) / "i18n" / "pseudo.json"


def _available():
    """`locale -a`, one name per entry."""
    return subprocess.run(["locale", "-a"], capture_output=True, text=True, check=True).stdout.split()


def generated_locale(preferred=("en_US.utf8", "en_GB.utf8")):
    """A generated UTF-8 locale other than C/POSIX; English ones first so GTK's own text stays English."""
    names = _available()
    for name in preferred:
        if name in names:
            return name
    for name in names:
        if name.lower().endswith((".utf8", ".utf-8")) and not name.startswith(("C.", "POSIX")):
            return name
    pytest.fail("no generated UTF-8 locale besides C (see locale -a)")


def require_locale(name):
    """`name` if `locale -a` lists it; fails the test otherwise (no silent skip)."""
    if name not in _available():
        pytest.fail(f"locale {name} is not generated (see /etc/locale.gen)")
    return name


def locale_env(language, lang):
    """Env overrides for an instance in `lang`, with `language` as LANGUAGE (None: unset)."""
    return {"LANG": lang, "LANGUAGE": language, "LC_ALL": None, "LC_MESSAGES": None}


def active_catalogue(code):
    """The `<code>` catalogue the release binary loads (scripts/ui-test.sh stages a copy), as recorded by scripts/i18n/pseudo.py."""
    if not PSEUDO_INFO.is_file():
        pytest.fail(f"{PSEUDO_INFO} missing: run scripts/i18n/pseudo.py after the last release build")
    info = json.loads(PSEUDO_INFO.read_text(encoding="utf-8"))
    mo = Path(info["active_locale_dir"]) / code / "LC_MESSAGES" / "tililix.mo"
    if not mo.is_file():
        pytest.fail(f"{mo} missing: rebuild (cargo build --release), then rerun scripts/i18n/pseudo.py")
    with mo.open("rb") as f:
        return gettext.GNUTranslations(f)


def msgstrs(catalogue, msgid):
    """Every msgstr of `msgid` in `catalogue`, under any context (tests need not know plan 2's contexts)."""
    found = set()
    for key, value in catalogue._catalog.items():
        source = key[0] if isinstance(key, tuple) else key
        if source == msgid or source.endswith("\x04" + msgid):
            found.add(value)
    assert found, f"{msgid!r} is not in the catalogue"
    return found
