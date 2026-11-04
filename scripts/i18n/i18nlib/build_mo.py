"""Packaging build: every po → .mo, the shared en identity, the translated desktop file.

The language list is the `po/*.po` glob and nothing else. `msgfmt --desktop`
silently writes an untranslated file when `-d` has no LINGUAS, so a LINGUAS
generated from the glob goes into a temp dir together with symlinks to the
po files, and the output must contain a `Comment[` line whenever some po
translates Comment.
"""

from __future__ import annotations

import os
import subprocess
import tempfile
from pathlib import Path

import polib

from .codes import CodeError, checked_code
from .pofile import MSGFMT_CHECKS

TOOLS = ("msgfmt", "msgen", "msgcat")
# Packaged files are read by every user, whatever umask the build ran under.
PACKAGED_MODE = 0o644


class BuildError(Exception):
    """A packaging step failed; the message names the file and quotes the tool."""


def _run(argv: list[str]) -> subprocess.CompletedProcess[str]:
    """Runs a gettext tool in the C locale; never raises on a non-zero exit."""
    env = {**os.environ, "LC_ALL": "C", "LANGUAGE": ""}
    return subprocess.run(argv, capture_output=True, text=True, check=False, env=env)


def languages(po_dir: Path) -> list[str]:
    """Codes of the shipped catalogues (the glob, sorted); a stem that is no code is an error."""
    codes = []
    for po in sorted(po_dir.glob("*.po")):
        if po.name.startswith("."):
            continue
        try:
            checked_code(po.stem)
        except CodeError:
            raise BuildError(f"{po.name}: not a language code") from None
        codes.append(po.stem)
    return codes


def compile_catalogues(po_dir: Path, pot: Path, en_identity: Path, dest: Path) -> list[str]:
    """`msgfmt` with MSGFMT_CHECKS of every po into `dest/<code>/LC_MESSAGES/tililix.mo`, then the en identity.

    Each `.mo` is written to a temp name, made PACKAGED_MODE and renamed, so
    a failure never leaves a truncated catalogue. Returns the codes compiled (en excluded).
    """
    codes = languages(po_dir)
    for code in codes:
        out_dir = dest / code / "LC_MESSAGES"
        out_dir.mkdir(parents=True, exist_ok=True)
        tmp = out_dir / f".tililix.mo.tmp.{os.getpid()}"
        proc = _run(["msgfmt", *MSGFMT_CHECKS, "-o", str(tmp), str(po_dir / f"{code}.po")])
        if proc.returncode != 0:
            tmp.unlink(missing_ok=True)
            raise BuildError(f"{code}.po: msgfmt {' '.join(MSGFMT_CHECKS)} failed:\n{proc.stderr.strip()}")
        os.chmod(tmp, PACKAGED_MODE)
        os.replace(tmp, out_dir / "tililix.mo")
    (dest / "en" / "LC_MESSAGES").mkdir(parents=True, exist_ok=True)
    proc = _run([str(en_identity), str(pot), str(dest)])
    if proc.returncode != 0:
        raise BuildError(f"en identity failed:\n{proc.stderr.strip()}")
    return codes


def _comment(template: Path) -> str | None:
    """The template's untranslated `Comment=` value."""
    for line in template.read_text(encoding="utf-8").splitlines():
        if line.startswith("Comment="):
            return line.removeprefix("Comment=")
    return None


def translates_comment(po_dir: Path, codes: list[str], template: Path) -> bool:
    """Whether some po has a translated (non-empty, non-fuzzy) msgstr for the template's Comment."""
    comment = _comment(template)
    if comment is None:
        return False
    for code in codes:
        entry = polib.pofile(str(po_dir / f"{code}.po")).find(comment)
        if entry is not None and entry.translated():
            return True
    return False


def build_desktop(po_dir: Path, template: Path, out: Path) -> None:
    """Writes the translated desktop file to `out` (via a temp name in its dir), PACKAGED_MODE."""
    codes = languages(po_dir)
    with tempfile.TemporaryDirectory(prefix="tililix-desktop-") as work:
        linguas = Path(work)
        (linguas / "LINGUAS").write_text("".join(f"{code}\n" for code in codes), encoding="utf-8")
        for code in codes:
            (linguas / f"{code}.po").symlink_to((po_dir / f"{code}.po").resolve())
        tmp = out.with_name(f".{out.name}.tmp.{os.getpid()}")
        proc = _run(["msgfmt", "--desktop", "--template", str(template), "-d", str(linguas), "-o", str(tmp)])
        if proc.returncode != 0:
            tmp.unlink(missing_ok=True)
            raise BuildError(f"msgfmt --desktop failed:\n{proc.stderr.strip()}")
        if "\nComment[" not in tmp.read_text(encoding="utf-8") and translates_comment(po_dir, codes, template):
            tmp.unlink(missing_ok=True)
            raise BuildError(f"{out.name}: no Comment[ line although a po translates Comment")
        os.chmod(tmp, PACKAGED_MODE)
        os.replace(tmp, out)
