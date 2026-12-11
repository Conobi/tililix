#!/usr/bin/python3
"""Puts argv[1]'s file content on the private display's CLIPBOARD and holds it for 90 s."""
import sys

import gi

gi.require_version("Gdk", "4.0")
gi.require_version("Gtk", "4.0")
from gi.repository import GLib, Gdk, Gtk  # noqa: E402

Gtk.init()
text = open(sys.argv[1], encoding="utf-8").read()
Gdk.Display.get_default().get_clipboard().set(text)
loop = GLib.MainLoop()
GLib.timeout_add_seconds(90, loop.quit)
loop.run()
