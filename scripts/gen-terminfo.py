#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.12"
# dependencies = []
# ///
"""Write packaging/terminfo/xterm-tililix-256color.terminfo from Ghostty's terminfo table.

The table is read from the pinned submodule (src/terminfo/ghostty.zig) by a
strict parser, not by building Ghostty or running infocmp: the output is then a
pure function of that one file and the Ghostty commit, whatever ncurses the
machine has. Tililix's differences: its own name, no overline (Smol, Rmol: the
renderer draws none), `Se` kept as the default-cursor reset (the terminal's
default cursor is the profile's, see Terminal::set_default_cursor), and
KEY_OVERRIDES for any k* string the key encoder disagrees with (the cargo test
tililix-vt/tests/terminfo_keys.rs is the judge).

Usage: scripts/gen-terminfo.py [--check]
  --check  write nothing; exit 1 when the committed file is stale.

Exit: 0 ok, 1 stale (--check), 2 cannot generate (the message says what to do).
"""

from __future__ import annotations

import argparse
import re
import subprocess
import sys
from dataclasses import dataclass
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
GHOSTTY = "crates/tililix-vt/ghostty"
SOURCE = f"{GHOSTTY}/src/terminfo/ghostty.zig"
OUTPUT = "packaging/terminfo/xterm-tililix-256color.terminfo"
NAMES = ("xterm-tililix-256color", "Tililix terminal emulator")
DROPPED = frozenset({"Smol", "Rmol"})
SE_RESET = r"\E[0 q"
# What a table without these cannot be Ghostty's: a parse that lost them is wrong.
REQUIRED = ("Smulx", "Setulc", "Sync", "Ss", "Se", "Tc", "kcuu1", "kf1", "smkx")
# k* capability -> terminfo value, for strings the key encoder sends differently
# from Ghostty's table. Filled from the failures of terminfo_keys.rs, if any.
KEY_OVERRIDES: dict[str, str] = {
    # The encoder sends a plain CR for keypad Enter even after `smkx`.
    "kent": "^M",
    # Modified F3 is CSI 13;m ~: CSI 1;m R would collide with cursor position reports.
    "kf15": r"\E[13;2~",
    "kf27": r"\E[13;5~",
    "kf39": r"\E[13;6~",
    "kf51": r"\E[13;3~",
    "kf63": r"\E[13;4~",
}
COMMIT = re.compile(r"[0-9a-f]{40}")
CAP_NAME = re.compile(r"[A-Za-z0-9]+")
STRING = r'"((?:[^"\\]|\\.)*)"'
CAP = re.compile(
    r"\.\{\s*\.name\s*=\s*" + STRING + r"\s*,\s*\.value\s*=\s*\.\{\s*\.(boolean|numeric|string)\s*=\s*"
    r"(\{\}|[0-9]+|" + STRING + r")\s*\}\s*\}\s*,"
)
ZIG_ESCAPES = {"\\": "\\", '"': '"', "'": "'", "n": "\n", "r": "\r", "t": "\t"}


class TerminfoError(Exception):
    """The table, a pin or the tooling is not what the generator expects; the message says what to do."""


@dataclass(frozen=True)
class Cap:
    """One capability: `kind` is boolean, numeric or string; `value` is "" , the digits, or terminfo text."""

    name: str
    kind: str
    value: str


def strip_comments(text: str) -> str:
    """Zig source without `//` comments, leaving string literals untouched."""
    out: list[str] = []
    i, n = 0, len(text)
    in_string = False
    while i < n:
        c = text[i]
        if in_string:
            out.append(c)
            if c == "\\" and i + 1 < n:
                out.append(text[i + 1])
                i += 2
                continue
            in_string = c != '"'
            i += 1
        elif c == '"':
            in_string = True
            out.append(c)
            i += 1
        elif text.startswith("//", i):
            end = text.find("\n", i)
            i = n if end < 0 else end
        else:
            out.append(c)
            i += 1
    if in_string:
        raise TerminfoError(f"{SOURCE}: unterminated string literal")
    return "".join(out)


def unescape_zig(body: str) -> str:
    """The characters a Zig string literal body stands for; only the escapes the table uses."""
    out: list[str] = []
    i = 0
    while i < len(body):
        c = body[i]
        if c != "\\":
            out.append(c)
            i += 1
            continue
        i += 1
        esc = body[i] if i < len(body) else ""
        if esc in ZIG_ESCAPES:
            out.append(ZIG_ESCAPES[esc])
            i += 1
        elif esc == "x" and re.fullmatch(r"[0-9a-fA-F]{2}", body[i + 1:i + 3]):
            out.append(chr(int(body[i + 1:i + 3], 16)))
            i += 3
        else:
            raise TerminfoError(f"{SOURCE}: unsupported string escape \\{esc}; teach unescape_zig about it")
    return "".join(out)


def check_value(name: str, value: str) -> None:
    """Refuses a string capability that would break the terminfo source around it.

    Printable ASCII only, and every comma escaped, because a raw comma ends the
    field and a newline would start a new one.
    """
    escaped = False
    for ch in value:
        if not 0x20 <= ord(ch) <= 0x7E:
            raise TerminfoError(f"{name}: value has a control or non-ASCII character: {value!r}")
        if escaped:
            escaped = False
        elif ch == "\\":
            escaped = True
        elif ch == ",":
            raise TerminfoError(f"{name}: value has an unescaped comma: {value!r}")
    if escaped:
        raise TerminfoError(f"{name}: value ends in a lone backslash: {value!r}")


def parse_zig(text: str) -> tuple[list[str], list[Cap]]:
    """The `ghostty` entry's names and capabilities, in source order.

    Every `.name =` must be consumed by the entry pattern: a shape the pattern
    does not know is an error, never a silently dropped capability.
    """
    text = strip_comments(text)
    names_block = re.search(r"\.names\s*=\s*&\.\{(.*?)\}", text, re.S)
    caps_at = text.find(".capabilities")
    if "pub const ghostty: Source" not in text or names_block is None or caps_at < 0:
        raise TerminfoError(f"{SOURCE}: no `pub const ghostty: Source` with names and capabilities")
    names = [unescape_zig(m) for m in re.findall(STRING, names_block.group(1))]
    body = text[caps_at:]
    caps: list[Cap] = []
    for m in CAP.finditer(body):
        name, kind, raw = unescape_zig(m[1]), m[2], m[3]
        if not CAP_NAME.fullmatch(name):
            raise TerminfoError(f"{SOURCE}: capability name {name!r} is not alphanumeric")
        if kind == "boolean":
            caps.append(Cap(name, kind, ""))
        elif kind == "numeric":
            caps.append(Cap(name, kind, raw))
        else:
            if m[4] is None:
                raise TerminfoError(f"{name}: a string capability without a string")
            value = unescape_zig(m[4])
            check_value(name, value)
            caps.append(Cap(name, kind, value))
    declared = len(re.findall(r"\.name\s*=", body))
    if declared != len(caps) or not caps:
        raise TerminfoError(
            f"{SOURCE}: {declared} capabilities declared but {len(caps)} parsed; "
            "the table's shape changed, teach parse_zig about it"
        )
    return names, caps


def apply_differences(
    caps: list[Cap], *, require: tuple[str, ...] = REQUIRED, overrides: dict[str, str] | None = None
) -> list[Cap]:
    """Tililix's table: Ghostty's minus DROPPED, with `overrides` (k* strings) applied."""
    overrides = KEY_OVERRIDES if overrides is None else overrides
    seen: set[str] = set()
    for cap in caps:
        if cap.name in seen:
            raise TerminfoError(f"{cap.name}: listed twice")
        seen.add(cap.name)
    for name in require:
        if name not in seen:
            raise TerminfoError(f"{name}: missing from the parsed table")
    se = next((c for c in caps if c.name == "Se"), None)
    if se is not None and se.value != SE_RESET:
        raise TerminfoError(
            f"Se is {se.value!r}, expected {SE_RESET!r}: the terminal's default cursor "
            "(Terminal::set_default_cursor) is only reached by `CSI 0 q`"
        )
    for name, value in overrides.items():
        if name not in seen or not name.startswith("k"):
            raise TerminfoError(f"override {name}: not a k* capability of the table")
        check_value(name, value)
    return [
        Cap(c.name, c.kind, overrides.get(c.name, c.value))
        for c in caps
        if c.name not in DROPPED
    ]


def render(caps: list[Cap], commit: str) -> str:
    """The terminfo source, in `Source.encode`'s layout, behind a provenance header."""
    lines = [
        "# xterm-tililix-256color: the terminfo entry of the Tililix terminal emulator.",
        f"# Generated by scripts/gen-terminfo.py from the Ghostty terminfo table at {commit}.",
        "# Do not edit: change the generator and run it again. Compile with `tic -x`.",
        "|".join(NAMES) + ",",
    ]
    for cap in caps:
        suffix = {"boolean": "", "numeric": f"#{cap.value}", "string": f"={cap.value}"}[cap.kind]
        lines.append(f"\t{cap.name}{suffix},")
    return "\n".join(lines) + "\n"


def git(cwd: Path, *args: str) -> str | None:
    """Stripped stdout of `git -C cwd args`, or None on any failure."""
    try:
        done = subprocess.run(["git", "-C", str(cwd), *args], capture_output=True, text=True, check=False)
    except OSError:
        return None
    return done.stdout.strip() if done.returncode == 0 else None


def ghostty_commit(root: Path) -> str:
    """The Ghostty commit: the submodule's HEAD, else the gitlink in the index.

    An empty submodule directory inside the superproject would answer with the
    superproject's own HEAD, so a checkout counts only when it has its own `.git`.
    """
    sub = root / GHOSTTY
    if (sub / ".git").exists():
        commit = git(sub, "rev-parse", "HEAD")
    else:
        fields = (git(root, "ls-files", "-s", "--", GHOSTTY) or "").split()
        commit = fields[1] if len(fields) > 1 and fields[0] == "160000" else None
    if commit is None or not COMMIT.fullmatch(commit):
        raise TerminfoError(f"cannot read the Ghostty commit of {GHOSTTY}; run: git submodule update --init")
    return commit


def generate(root: Path) -> str:
    """The text `OUTPUT` must hold for the submodule checked out under `root`."""
    path = root / SOURCE
    try:
        text = path.read_text(encoding="utf-8")
    except OSError as err:
        raise TerminfoError(f"{SOURCE}: cannot read it ({err.strerror}); run: git submodule update --init") from err
    _, caps = parse_zig(text)
    return render(apply_differences(caps), ghostty_commit(root))


def main(argv: list[str] | None = None) -> int:
    """CLI entry point."""
    parser = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    parser.add_argument("--check", action="store_true")
    args = parser.parse_args(argv)
    try:
        text = generate(ROOT)
    except TerminfoError as err:
        print(f"gen-terminfo: {err}", file=sys.stderr)
        return 2
    target = ROOT / OUTPUT
    if args.check:
        if not target.exists() or target.read_text(encoding="utf-8") != text:
            print(f"gen-terminfo: {OUTPUT} is stale; run scripts/gen-terminfo.py", file=sys.stderr)
            return 1
        return 0
    target.parent.mkdir(parents=True, exist_ok=True)
    target.write_text(text, encoding="utf-8", newline="\n")
    return 0


if __name__ == "__main__":
    sys.exit(main())
