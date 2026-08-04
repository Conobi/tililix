"""Action constants and xdotool keybind mappings."""

import subprocess
import time

DBUS_ACTIONS = {
    "new-session": "win.new-session",
    "close-session": "win.close-session",
    "next-session": "win.next-session",
    "prev-session": "win.prev-session",
    "first-session": "win.first-session",
    "last-session": "win.last-session",
}

KEYBINDS = {
    "session.add-right": "ctrl+alt+r",
    "session.add-down": "ctrl+alt+d",
    "session.add-auto": "ctrl+alt+a",
    "session.focus-left": "alt+Left",
    "session.focus-right": "alt+Right",
    "session.focus-up": "alt+Up",
    "session.focus-down": "alt+Down",
    "terminal.close": "ctrl+shift+w",
}


def send_keys(key_string, delay=0.1):
    """Send a key combination via xdotool and wait for processing."""
    subprocess.run(
        ["xdotool", "key", "--clearmodifiers", key_string],
        check=True,
        timeout=5,
    )
    time.sleep(delay)
