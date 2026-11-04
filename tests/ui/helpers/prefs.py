"""Preferences-dialog lookups that survive the dialog being replaced.

Adding, cloning or deleting a profile closes the preferences dialog and
opens a new one, and the closing dialog's widgets can stay SHOWING for a
while: lookups scope to the new editor, and a click acts on the node its
wait found instead of looking it up again.
"""

import tomllib

import gi
gi.require_version("GLib", "2.0")
from gi.repository import GLib


def showing_button(atspi, name):
    """The SHOWING push button named `name`, or None."""
    for b in atspi.find_all_by_role("push_button"):
        if (b.get_name() or "") == name and atspi.is_showing(b):
            return b
    return None


def showing_row(atspi, title):
    """The SHOWING preferences list row titled `title`, or None."""
    for row in atspi.find_all_by_role("list_item"):
        if (row.get_name() or "") == title and atspi.is_showing(row):
            return row
    return None


def _under(node, title):
    """Whether an ancestor of `node` is named `title` (the editor's navigation page).

    False when the closing dialog's widgets are destroyed during the walk
    (AT-SPI then raises for the vanished node): it was not the new editor.
    """
    try:
        node = node.get_parent()
        while node is not None:
            if (node.get_name() or "") == title:
                return True
            node = node.get_parent()
    except GLib.Error:
        return False
    return False


def editor_button(atspi, name, profile):
    """The SHOWING button `name` on the editor page of `profile`, or None."""
    for b in atspi.find_all_by_role("push_button"):
        if (b.get_name() or "") == name and atspi.is_showing(b) and _under(b, profile):
            return b
    return None


def editor_entry(atspi, profile):
    """The first SHOWING text entry on the editor page of `profile` (its Name), or None."""
    for e in atspi.find_all_by_role("text"):
        if atspi.is_showing(e) and _under(e, profile):
            return e
    return None


def click_when_showing(atspi, find, msg, click=None):
    """Waits until `find()` returns a node, then acts on that same node.

    A second lookup after the wait could miss a node that was there a
    moment before, as dialogs get replaced. `click(node)` replaces the
    default AT-SPI action (entries need a pointer click to take focus).
    """
    found = []

    def present():
        found[:] = [find()]
        return found[0] is not None

    atspi.wait_for(present, msg=msg)
    (click or atspi.do_action)(found[0])


def saved_profiles(config_path):
    """Profile names in the config file on disk, or an empty set mid-write.

    The app rewrites the file in place, so a read can see it truncated or
    half written; that never counts as a profile being gone.
    """
    try:
        with open(config_path, "rb") as f:
            return set(tomllib.load(f).get("profiles", {}))
    except tomllib.TOMLDecodeError:
        return set()
