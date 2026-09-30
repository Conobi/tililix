"""Action constants and xdotool keybind mappings."""

import subprocess
import time

KEYBINDS = {
    "pane.split-right": "ctrl+alt+r",
    "pane.split-down": "ctrl+alt+d",
    "pane.split-auto": "ctrl+alt+a",
    "pane.focus-left": "alt+Left",
    "pane.focus-right": "alt+Right",
    "pane.focus-up": "alt+Up",
    "pane.focus-down": "alt+Down",
    "terminal.close": "ctrl+shift+w",
    "tab.toggle-maximize": "ctrl+shift+x",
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
