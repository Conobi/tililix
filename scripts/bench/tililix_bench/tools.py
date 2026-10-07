"""Which external tools the kit can use, and which scenarios a missing one skips.

A missing optional tool skips its scenario with a message, never a failure.
vtebench, hyperfine and kitty serve the throughput scenarios. They are
detected and listed already, so the tools table shows what a later run will
need.
"""

import ctypes.util
import shutil

INSTALL = {
    "Xvfb": "sudo pacman -S xorg-server-xvfb",
    "xdotool": "sudo pacman -S xdotool",
    "dbus-run-session": "sudo pacman -S dbus",
    "stress-ng": "sudo pacman -S stress-ng",
    "perf": "sudo pacman -S perf",
    "taskset": "sudo pacman -S util-linux",
    "systemd-run": "sudo pacman -S systemd",
    "hyperfine": "sudo pacman -S hyperfine",
    "kitty": "sudo pacman -S kitty",
    "vtebench": "cargo install --git https://github.com/alacritty/vtebench",
}
REQUIRED = ("Xvfb", "xdotool", "dbus-run-session")
NEEDS = {
    "smoke": (),
    "flood": (),
    "hog": ("stress-ng",),
    "flood-hog": ("stress-ng",),
}


def detect(which=shutil.which):
    """Path of every known tool, None when missing."""
    return {name: which(name) for name in INSTALL}


def missing_required(found):
    """Tools without which no scenario can run."""
    return [name for name in REQUIRED if not found.get(name)]


def skip_reason(scenario, found):
    """Why `scenario` cannot run here, or None."""
    for tool in NEEDS[scenario]:
        if not found.get(tool):
            return f"{scenario}: skipped, {tool} not found (install: {INSTALL[tool]})"
    return None


def table(found):
    """One line per tool: its path, or how to install it."""
    lines = ["tools:"]
    for name in INSTALL:
        lines.append(f"  {name:<18}{found.get(name) or f'missing (install: {INSTALL[name]})'}")
    return "\n".join(lines) + "\n"


def xtst_available(find=ctypes.util.find_library):
    """Whether the injector's libraries (libX11, libXtst) are installed."""
    return find("X11") is not None and find("Xtst") is not None
