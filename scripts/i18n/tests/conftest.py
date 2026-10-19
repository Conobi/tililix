"""Puts scripts/i18n on sys.path and fails loudly when gettext tools are missing."""

import pathlib
import shutil
import sys

from hypothesis import settings

I18N_DIR = pathlib.Path(__file__).resolve().parents[1]
sys.path.insert(0, str(I18N_DIR))

_MISSING = [t for t in ("msgcat", "msgfmt", "msginit", "msgmerge") if shutil.which(t) is None]
if _MISSING:
    raise RuntimeError(f"gettext tools missing from PATH: {', '.join(_MISSING)}")

settings.register_profile("default", deadline=None, database=None)
settings.load_profile("default")
