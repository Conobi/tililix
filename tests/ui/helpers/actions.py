"""Action constants and xdotool keybind mappings."""

import subprocess
import time

KEYBINDS = {
    "session.add-right": "ctrl+alt+r",
    "session.add-down": "ctrl+alt+d",
    "session.add-auto": "ctrl+alt+a",
    "session.focus-left": "alt+Left",
    "session.focus-right": "alt+Right",
    "session.focus-up": "alt+Up",
    "session.focus-down": "alt+Down",
    "terminal.close": "ctrl+shift+w",
    "session.toggle-maximize": "ctrl+shift+x",
}


def send_keys(key_string, delay=0.1):
    """Send a key combination via xdotool and wait for processing."""
    subprocess.run(
        ["xdotool", "key", "--clearmodifiers", key_string],
        check=True,
        timeout=5,
    )
    time.sleep(delay)


def type_text(text, delay=0.1):
    """Type literal text via xdotool, then wait for processing."""
    subprocess.run(
        ["xdotool", "type", "--clearmodifiers", "--delay", "20", text],
        check=True,
        timeout=10,
    )
    time.sleep(delay)
