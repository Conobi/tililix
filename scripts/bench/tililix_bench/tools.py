"""Which external tools the kit can use, and which scenarios a missing one skips.

A missing optional tool skips its scenario with a message, never a failure.
vtebench, hyperfine and kitty serve the throughput scenarios. The throughput
scenario skips each missing tool on its own and is skipped as a whole only
when none of hyperfine, kitten and vtebench can run.
"""

import ctypes.util
import shutil
from pathlib import Path

INSTALL = {
    "Xvfb": "sudo pacman -S xorg-server-xvfb",
    "xdotool": "sudo pacman -S xdotool",
    "dbus-run-session": "sudo pacman -S dbus",
    "stress-ng": "sudo pacman -S stress-ng",
    "perf": "sudo pacman -S perf",
    "taskset": "sudo pacman -S util-linux",
    "systemd-run": "sudo pacman -S systemd",
    "hyperfine": "sudo pacman -S hyperfine",
    "kitten": "sudo pacman -S kitty",
    "vtebench": "cargo install --git https://github.com/alacritty/vtebench",
}
REQUIRED = ("Xvfb", "xdotool", "dbus-run-session")
NEEDS = {
    "smoke": (),
    "flood": (),
    "hog": ("stress-ng",),
    "flood-hog": ("stress-ng",),
    "hog-probe": ("stress-ng",),
    "idle": (),
    "memory": (),
    "adversary": (),
}


def detect(which=shutil.which):
    """Path of every known tool, None when missing."""
    return {name: which(name) for name in INSTALL}


def missing_required(found):
    """Tools without which no scenario can run."""
    return [name for name in REQUIRED if not found.get(name)]


VTEBENCH_HINT = "clone https://github.com/alacritty/vtebench and pass --vtebench-benchmarks <clone>/benchmarks"


def throughput_skips(found, vtebench_benchmarks):
    """Per throughput tool, why it cannot run here, or None. vtebench also needs its benchmark directory."""
    skips = {
        "hyperfine": None
        if found.get("hyperfine")
        else f"throughput: hyperfine skipped, not found (install: {INSTALL['hyperfine']})",
        "kitten": None
        if found.get("kitten")
        else f"throughput: kitten __benchmark__ skipped, kitten not found (install: {INSTALL['kitten']})",
    }
    if not found.get("vtebench"):
        skips["vtebench"] = f"throughput: vtebench skipped, not found (install: {INSTALL['vtebench']})"
    elif vtebench_benchmarks is None:
        skips["vtebench"] = f"throughput: vtebench skipped, no benchmark directory ({VTEBENCH_HINT})"
    elif not Path(vtebench_benchmarks).is_dir():
        skips["vtebench"] = f"throughput: vtebench skipped, {vtebench_benchmarks} is not a directory"
    else:
        skips["vtebench"] = None
    return skips


def skip_reason(scenario, found, vtebench_benchmarks=None):
    """Why `scenario` cannot run here, or None."""
    if scenario == "throughput":
        if all(throughput_skips(found, vtebench_benchmarks).values()):
            return "throughput: skipped, none of hyperfine, kitten, vtebench can run here"
        return None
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
