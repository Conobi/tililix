"""Advisory `flock` locks under `target/i18n/locks/` (shared with update-pot.py)."""

import fcntl
import os
from collections.abc import Iterator
from contextlib import contextmanager
from pathlib import Path

from .codes import checked_code


def lock_dir(root: Path) -> Path:
    """`<root>/target/i18n/locks`, created on demand."""
    path = root / "target" / "i18n" / "locks"
    path.mkdir(parents=True, exist_ok=True)
    return path


@contextmanager
def file_lock(path: Path) -> Iterator[None]:
    """Hold an exclusive `flock` on `path`, waiting for any other holder."""
    fd = os.open(path, os.O_RDWR | os.O_CREAT | os.O_CLOEXEC, 0o644)
    try:
        fcntl.flock(fd, fcntl.LOCK_EX)
        yield
    finally:
        os.close(fd)


def language_lock(root: Path, code: str):
    """The lock guarding `po/<code>.po`; take it before reading the po to change it."""
    return file_lock(lock_dir(root) / f"{checked_code(code)}.lock")
