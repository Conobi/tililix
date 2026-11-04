"""Catalogue files on disk: load, crash-safe commit, stale temps, new languages.

A commit writes `po/.<lang>.po.tmp.<pid>` with polib, normalises it with
`msgcat` (gettext's own writer, so `check.py merged` stays a byte comparison),
fsyncs it, checks it with `msgfmt` and MSGFMT_CHECKS, then renames it over
the po. The po is therefore always either the previous or the next complete
version.
"""

import os
import subprocess
import tempfile
from collections.abc import Callable
from pathlib import Path

import polib

from .codes import checked_code

Hook = Callable[[str], None]
# The msgfmt checks every catalogue passes, wherever it is compiled or merged:
# a po committed here must not fail `check.py msgfmt` or the packaging build.
MSGFMT_CHECKS = ("-c", "--check-accelerators=_")


class ToolError(RuntimeError):
    """A gettext tool failed; the message carries the end of its stderr."""


def run_tool(argv: list[str]) -> None:
    """Run a gettext tool (argv list, C locale for stable messages); raise on failure."""
    done = subprocess.run(argv, capture_output=True, text=True, env={**os.environ, "LC_ALL": "C"})
    if done.returncode != 0:
        raise ToolError(f"{argv[0]} failed: {done.stderr.strip()[-2000:]}")


def load_po(path: Path) -> polib.POFile:
    """Parse a po without rewrapping it (`msgcat` owns the layout)."""
    return polib.pofile(str(path), wrapwidth=0)


def render_po(po: polib.POFile) -> str:
    """polib's text, minus the empty `#` line polib invents for a header without comment."""
    text = po.__unicode__()
    if not po.header:
        text = text.removeprefix("#\n")
    return text if text.endswith("\n") else text + "\n"


def temp_path(po_path: Path) -> Path:
    """`po/.<lang>.po.tmp.<pid>`: hidden, so the `po/*.po` glob never sees it."""
    return po_path.with_name(f".{po_path.name}.tmp.{os.getpid()}")


def remove_stale_temps(po_dir: Path, code: str) -> list[Path]:
    """Delete every `.<code>.po.tmp.*` left by a crash; call under the language lock."""
    return remove_stale_temps_of(po_dir / f"{checked_code(code)}.po")


def remove_stale_temps_of(path: Path) -> list[Path]:
    """Delete every `temp_path(path)` a crashed process left; call under the lock guarding `path`."""
    stale = sorted(path.parent.glob(f".{path.name}.tmp.*"))
    for temp in stale:
        temp.unlink(missing_ok=True)
    return stale


def _fsync_path(path: Path, flags: int = os.O_RDONLY) -> None:
    """fsync a file or, with O_DIRECTORY, a directory entry table."""
    fd = os.open(path, flags)
    try:
        os.fsync(fd)
    finally:
        os.close(fd)


def write_atomically(path: Path, text: str) -> None:
    """Replace `path` with `text` through an fsynced temp; on any failure the old file stays."""
    tmp = temp_path(path)
    try:
        tmp.write_text(text, encoding="utf-8")
        _fsync_path(tmp)
        os.replace(tmp, path)
    except BaseException:
        tmp.unlink(missing_ok=True)
        raise
    _fsync_path(path.parent, os.O_RDONLY | os.O_DIRECTORY)


def commit_po(po: polib.POFile, po_path: Path, hook: Hook = lambda step: None) -> None:
    """Atomically replace `po_path` with `po`; on any failure the old file stays."""
    tmp = temp_path(po_path)
    try:
        hook("write")
        tmp.write_text(render_po(po), encoding="utf-8")
        hook("msgcat")
        run_tool(["msgcat", "-o", str(tmp), str(tmp)])
        hook("fsync")
        _fsync_path(tmp)
        hook("msgfmt")
        run_tool(["msgfmt", *MSGFMT_CHECKS, "-o", os.devnull, str(tmp)])
        hook("replace")
        os.replace(tmp, po_path)
    except BaseException:
        tmp.unlink(missing_ok=True)
        raise
    _fsync_path(po_path.parent, os.O_RDONLY | os.O_DIRECTORY)
    hook("done")


def new_po(pot_path: Path, code: str, plural_forms: str) -> polib.POFile:
    """`msginit --no-translator` from the pot, untranslated, with the `plural_forms` override applied.

    msginit fills every msgstr with its msgid for English locales; those
    copies are cleared so that en_GB gets translated like any language.
    """
    with tempfile.TemporaryDirectory(prefix="tililix-msginit-") as scratch:
        out = Path(scratch) / f"{checked_code(code)}.po"
        run_tool(["msginit", "--no-translator", "-l", code, "-i", str(pot_path), "-o", str(out)])
        po = load_po(out)
    for entry in po:
        entry.msgstr = ""
        entry.msgstr_plural = {index: "" for index in entry.msgstr_plural}
    if plural_forms:
        po.metadata["Plural-Forms"] = plural_forms
    return po
