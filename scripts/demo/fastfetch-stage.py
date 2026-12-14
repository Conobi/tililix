#!/usr/bin/env python3
"""Derives the screenshots' fastfetch config from a demo config: fastfetch-stage.py SRC DST LOGO.

Narrower (about 47 columns with the logo), a portrait logo sized to its own aspect ratio, the
user and terminal named in the header, a fixed uptime, and rows coloured top to bottom in the
256-colour approximation of the lesbian pride flag. Only the icons and wording of the source
config's rows are kept. Run with `python3 -I`.
"""
import json
import re
import sys

PRIDE = [166, 208, 215, 231, 169, 132, 125]
VALUES = {                      # staged, obviously fake values
    "OS": "Hannah Montana Linux", "Kernel": "Linux 7.3.8", "Packages": "2048 (dpkg)",
    "Shell": "zsh 5.9", "Host": "Demo Machine 1.0", "CPU": "AMD EPYC 9965 (384)",
    "GPU": "GeForce RTX 5090", "Memory": "41.6 / 128.0 GiB", "Disk": "7.4 / 20.0 TB",
}
ICONS = {"OS": "\uf108"}       # a desktop: the source's Arch glyph would not suit another distribution, Tux is the Kernel's
src, dst, logo = sys.argv[1:4]
with open(src, encoding="utf-8") as f:
    cfg = json.load(f)


def sgr(i, rows, bold=False):
    """The SGR parameters of row `i` of `rows`, spread over the pride palette."""
    return ("1;" if bold else "") + f"38;5;{PRIDE[i * len(PRIDE) // rows]}"


def title(name, i, rows):
    """A section title in row `i`'s colour, with an underline exactly as wide as the title."""
    return [{"type": "custom", "format": f"{{#{sgr(i, rows, True)}}}{name}{{#}}"},
            {"type": "custom", "format": f"{{#{sgr(i, rows)}}}{'─' * len(name)}{{#}}"}]


src_modules = [m for m in cfg["modules"] if m != "break" and not m.get("key", "").endswith("Host")]
rows = len(src_modules) - 1   # every module but the colour bar is one coloured row
mods, i = [], 0
for m in src_modules:
    fmt = m.get("format", "")
    if m["type"] == "colors":
        dots = "".join(f"{{#{c}}}●{{#}} " for c in range(31, 38))   # the scheme's own ANSI colours
        mods += ["break", {"type": "custom", "format": dots}]
        continue
    if m["type"] == "custom" and "demo" in fmt:
        continue                                    # the "user @ terminal" header
    if m["type"] == "custom" and re.match(r"\{#\d+\}[╭├╰]", fmt):
        name = re.search(r"\{#1\}(\w+)", fmt)
        if name:                                    # a section title; the closing rule is dropped
            if mods:
                mods.append("break")
            mods += title(name.group(1), i, rows)
    else:
        key = re.match(r"│\s*([^\sA-Za-z0-9]*)\s*([A-Za-z]+)$", m["key"])
        icon, name = key.groups()
        icon = ICONS.get(name, icon)
        row = {"key": f"{icon} {name}", "keyColor": sgr(i, rows)}
        if m["type"] == "uptime":
            row.update(type="custom", format="2 days, 4 hours")
        elif m["type"] == "custom":
            row.update(type="custom", format=VALUES[name])
        else:
            row["type"] = m["type"]
        mods.append(row)
    i += 1
cfg["modules"] = mods
cfg["logo"] = {"type": "kitty", "source": logo, "height": 12, "width": 15,
               "padding": {"top": 3, "left": 1, "right": 1}}
cfg["display"] = {"separator": " ", "key": {"width": 12}}
with open(dst, "w", encoding="utf-8") as f:
    json.dump(cfg, f, ensure_ascii=False, indent=2)
