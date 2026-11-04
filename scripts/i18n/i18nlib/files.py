"""Crash-safe file replacement (stdlib only, so scripts without polib can use it).

A replacement writes a hidden temp beside the target, fsyncs it, renames it
over the target and fsyncs the directory: the target is always either the
previous or the next complete version.
"""

import os
from pathlib import Path


def temp_path(path: Path) -> Path:
    """`.<name>.tmp.<pid>` beside `path`: hidden, so the `po/*.po` glob never sees it."""
    return path.with_name(f".{path.name}.tmp.{os.getpid()}")


def remove_stale_temps_of(path: Path) -> list[Path]:
    """Delete every `temp_path(path)` a crashed process left; call under the lock guarding `path`."""
    stale = sorted(path.parent.glob(f".{path.name}.tmp.*"))
    for temp in stale:
        temp.unlink(missing_ok=True)
    return stale


def fsync_path(path: Path, flags: int = os.O_RDONLY) -> None:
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
        fsync_path(tmp)
        os.replace(tmp, path)
    except BaseException:
        tmp.unlink(missing_ok=True)
        raise
    fsync_path(path.parent, os.O_RDONLY | os.O_DIRECTORY)
