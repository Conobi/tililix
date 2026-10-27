#!/usr/bin/env python3
"""Writes Tililix's Nerd Font constraint table from Ghostty's generated nerd_font_tables.zig.

Run it after every Ghostty submodule bump:

    scripts/gen-nerd-constraints.py crates/tililix-vt/ghostty/src/font/nerd_font_tables.zig \
        "$(git -C crates/tililix-vt/ghostty rev-parse --short=9 HEAD)" \
        crates/tililix-render/src/font/nerd_constraints.rs

Usage: gen-nerd-constraints.py [--check] <nerd_font_tables.zig> <ghostty commit> <out.rs>

With --check, nothing is written: the exit status is 1 when <out.rs> differs from what the
script would write (a submodule bump without a rerun), 0 when it matches.
"""
import os
import re
import subprocess
import sys
import tempfile

ENUMS = {
    "size": ("Size", {"none": "None", "fit": "Fit", "cover": "Cover",
                      "fit_cover1": "FitCover1", "stretch": "Stretch"}),
    "align_horizontal": ("Align", {"none": "None", "start": "Start", "end": "End",
                                   "center": "Center", "center1": "Center1"}),
    "align_vertical": ("Align", {"none": "None", "start": "Start", "end": "End",
                                 "center": "Center", "center1": "Center1"}),
    "height": ("Height", {"cell": "Cell", "icon": "Icon"}),
}
FLOATS = {"pad_top", "pad_left", "pad_right", "pad_bottom", "relative_width",
          "relative_height", "relative_x", "relative_y"}


LICENCE = """\
MIT License

Copyright (c) 2024 Mitchell Hashimoto, Ghostty contributors

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
"""


def ints(src, name):
    m = re.search(r"pub const %s: \[(\d+)\]u16 = \.\{([^}]*)\};" % name, src)
    if not m:
        sys.exit(f"no {name} in input")
    values = [int(v) for v in m.group(2).replace("\n", " ").split(",") if v.strip()]
    if len(values) != int(m.group(1)):
        sys.exit(f"{name}: {len(values)} values, expected {m.group(1)}")
    return values


def stage3(src):
    m = re.search(r"pub const stage3: \[(\d+)\]Elem = \.\{\n(.*?)\n        \};", src, re.S)
    if not m:
        sys.exit("no stage3 in input")
    entries, current = [], None
    for line in m.group(2).splitlines():
        line = line.strip()
        if line == "null,":
            entries.append(None)
        elif line == ".{":
            current = {}
        elif line == "},":
            entries.append(current)
            current = None
        else:
            f = re.fullmatch(r"\.(\w+) = (.+),", line)
            if not f or current is None:
                sys.exit(f"unexpected stage3 line: {line!r}")
            current[f.group(1)] = f.group(2)
    if len(entries) != int(m.group(1)):
        sys.exit(f"stage3: {len(entries)} entries, expected {m.group(1)}")
    if entries[0] is not None:
        sys.exit("stage3[0] must be null")
    return entries


def rust_constraint(fields):
    parts = []
    for key, value in fields.items():
        if key in ENUMS:
            ty, names = ENUMS[key]
            parts.append(f"{key}: {ty}::{names[value.lstrip('.')]}")
        elif key in FLOATS:
            parts.append(f"{key}: {float(value)!r}")
        elif key == "max_xy_ratio":
            parts.append(f"max_xy_ratio: Some({float(value)!r})")
        elif key == "max_constraint_width":
            parts.append(f"max_constraint_width: {int(value)}")
        else:
            sys.exit(f"unknown constraint field {key}")
    return "Constraint { " + ", ".join(parts + ["..Constraint::NONE"]) + " }"


def main():
    args = sys.argv[1:]
    check = args[:1] == ["--check"]
    if check:
        args = args[1:]
    if len(args) != 3:
        sys.exit(__doc__)
    src_path, commit, out_path = args
    with open(src_path, encoding="utf-8") as f:
        src = f.read()
    s1, s2, s3 = ints(src, "stage1"), ints(src, "stage2"), stage3(src)
    ranges = []
    for cp in range(0x110000):
        idx = s2[s1[cp >> 8] + (cp & 0xFF)]
        if idx == 0:
            continue
        if ranges and ranges[-1][1] == cp - 1 and ranges[-1][2] == idx - 1:
            ranges[-1][1] = cp
        else:
            ranges.append([cp, cp, idx - 1])
    lines = [
        "//! Nerd Font glyph constraints, generated by `scripts/gen-nerd-constraints.py` from",
        f"//! Ghostty's `src/font/nerd_font_tables.zig` (submodule commit {commit}), itself",
        "//! generated from the Nerd Fonts patcher's attributes and scale groups. Do not edit by",
        "//! hand: rerun the script after a Ghostty bump.",
        "//!",
        "//! Ghostty's licence, which covers this table:",
        "//!",
    ]
    lines += [("//! " + l).rstrip() for l in LICENCE.splitlines()]
    lines += [
        "",
        "use super::fit::{Align, Constraint, Height, Size};",
        "",
        "/// Distinct constraints; `RANGES` indexes them.",
        f"pub(crate) static CONSTRAINTS: [Constraint; {len(s3) - 1}] = [",
    ]
    lines += [f"    {rust_constraint(e)}," for e in s3[1:]]
    lines += [
        "];",
        "",
        "/// (first, last, index into `CONSTRAINTS`): sorted, disjoint, inclusive codepoint ranges.",
        f"pub(crate) static RANGES: [(u32, u32, u16); {len(ranges)}] = [",
    ]
    lines += [f"    (0x{lo:X}, 0x{hi:X}, {i})," for lo, hi, i in ranges]
    lines += ["];", ""]
    target = out_path
    if check:
        fd, target = tempfile.mkstemp(suffix=".rs")
        os.close(fd)
    try:
        with open(target, "w", encoding="utf-8") as f:
            f.write("\n".join(lines))
        # The committed table is in rustfmt's layout, so `cargo fmt --check` passes on it.
        subprocess.run(["rustfmt", "--edition", "2021", target], check=True)
        if check:
            with open(target, encoding="utf-8") as f, open(out_path, encoding="utf-8") as g:
                if f.read() != g.read():
                    sys.exit(f"{out_path} is stale: rerun this script without --check")
            print(f"{out_path} matches Ghostty {commit}")
            return
    finally:
        if check:
            os.unlink(target)
    print(f"{len(s3) - 1} constraints, {len(ranges)} ranges -> {out_path}")


main()
