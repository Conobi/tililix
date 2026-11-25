"""GNOME Files (nautilus-python) menu items that open a Tililix window in a folder.

Installed as <prefix>/share/nautilus-python/extensions/tililix.py. Runs inside
Files: nothing here may raise into it, change its environment or touch the
process-wide gettext domain.
"""

import functools
import gettext
import logging
import os
import shutil
import subprocess
import threading
from pathlib import Path

log = logging.getLogger("tililix")


def find_tililix() -> str | None:
    """Absolute path of `tililix` on the current PATH, looked up at every call."""
    return shutil.which("tililix")


def folder_to_open(path: str | None, is_directory: bool, count: int = 1) -> str | None:
    """The folder that gets an item, or None.

    `path` is the location's local path (None for Trash, Recent, Search or any
    location without one); `count` is the number of selected items.
    """
    if count != 1 or not is_directory or not path or not os.path.isabs(path):
        return None
    return path


def launch_argv(tililix: str, path: str) -> list[bytes | str]:
    """argv for a new window in `path`; the path stays bytes so non-UTF-8 names survive."""
    return [tililix, "--cwd", os.fsencode(path)]


def locale_dir(extension_file: str) -> Path:
    """`<prefix>/share/locale` for `<prefix>/share/nautilus-python/extensions/<file>`.

    The file is resolved first: Nix profiles symlink it into the store.
    """
    return Path(extension_file).resolve().parents[2] / "locale"


@functools.cache
def translator(localedir: Path) -> gettext.NullTranslations:
    """The `tililix` catalogue for the process language; English when absent."""
    return gettext.translation("tililix", localedir, fallback=True)


def launch(tililix: str, path: str) -> threading.Thread | None:
    """Start a detached Tililix window in `path`; the returned thread reaps the child.

    Errors are logged, never raised. The thread ends when the child exits and
    logs a non-zero status. None when the process could not be spawned.
    """
    try:
        child = subprocess.Popen(
            launch_argv(tililix, path),
            stdin=subprocess.DEVNULL,
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
            start_new_session=True,
        )
    except Exception:
        log.exception("could not start tililix in %r", path)
        return None

    def reap() -> None:
        try:
            status = child.wait()
        except Exception:
            log.exception("could not wait for tililix")
            return
        if status != 0:
            log.warning("tililix exited with status %s for %r", status, path)

    thread = threading.Thread(target=reap, name="tililix-reaper", daemon=True)
    thread.start()
    return thread


try:
    from gi.repository import GObject, Nautilus
except ImportError:  # imported outside Files (tests, tools): pure helpers only
    Nautilus = None


if Nautilus is not None:

    class TililixMenuProvider(GObject.GObject, Nautilus.MenuProvider):
        """Adds "Open in Tililix" (folder) and "Open Tililix Here" (background)."""

        def _item(self, name: str, label: str, path: str) -> "Nautilus.MenuItem":
            """A menu item whose activation opens a window in `path`."""
            item = Nautilus.MenuItem(name=name, label=label)
            item.connect("activate", lambda _item: self._open(path))
            return item

        def _open(self, path: str) -> None:
            """Launch Tililix in `path`, looking the executable up again."""
            tililix = find_tililix()
            if tililix is None:
                log.warning("tililix is no longer on PATH")
                return
            launch(tililix, path)

        def get_file_items(self, *args):
            """Item for exactly one selected folder; the last argument is the file list."""
            try:
                files = args[-1]
                if find_tililix() is None or len(files) != 1:
                    return []
                path = folder_to_open(
                    files[0].get_location().get_path(), files[0].is_directory(), len(files)
                )
                if path is None:
                    return []
                pgettext = translator(locale_dir(__file__)).pgettext
                # Translators: [menu-item] GNOME Files › folder context menu. Opens a Tililix window in the selected folder. Max 30 chars.
                label = pgettext("files-menu", "Open in Tililix")
                return [self._item("Tililix::open-folder", label, path)]
            except Exception:
                log.exception("could not build the folder menu")
                return []

        def get_background_items(self, *args):
            """Item for the folder being viewed; the last argument is that folder."""
            try:
                folder = args[-1]
                if find_tililix() is None:
                    return []
                path = folder_to_open(folder.get_location().get_path(), folder.is_directory())
                if path is None:
                    return []
                pgettext = translator(locale_dir(__file__)).pgettext
                # Translators: [menu-item] GNOME Files › empty-space context menu. Opens a Tililix window in the folder being viewed. Max 30 chars.
                label = pgettext("files-menu", "Open Tililix Here")
                return [self._item("Tililix::open-background", label, path)]
            except Exception:
                log.exception("could not build the background menu")
                return []
