"""Puts scripts/i18n on sys.path and fails loudly when gettext tools are missing."""

import pathlib
import shutil
import sys
import textwrap

import pytest
from hypothesis import settings

I18N_DIR = pathlib.Path(__file__).resolve().parents[1]
sys.path.insert(0, str(I18N_DIR))

_MISSING = [t for t in ("msgcat", "msgfmt", "msginit", "msgmerge") if shutil.which(t) is None]
if _MISSING:
    raise RuntimeError(f"gettext tools missing from PATH: {', '.join(_MISSING)}")

settings.register_profile("default", deadline=None, database=None)
settings.load_profile("default")


@pytest.fixture
def repo(tmp_path: pathlib.Path):
    """Returns `make(files)`: writes {relative path: text} under a fresh root."""

    def make(files: dict[str, str]) -> pathlib.Path:
        for rel, text in files.items():
            path = tmp_path / rel
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text(textwrap.dedent(text), encoding="utf-8")
        return tmp_path

    return make
