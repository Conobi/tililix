#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.10"
# dependencies = ["fonttools==4.55.0"]
# ///
"""Catalogue test fixtures for tililix-render: renamed, subset copies of Fira Code 6.2.

Fira Code is OFL-1.1 with no Reserved Font Name, so renamed modified copies are allowed;
the licence text ships next to them. Glyph shapes do not matter to the catalogue: each
fixture only differs in its name table, OS/2 weight, head revision, cmap and advances.

Usage (from any directory; inputs are passed as paths):
  uv run --script scripts/gen-catalog-fixtures.py \
      <FiraCode-Regular.ttf> <FiraCode-VF.ttf> <out_dir>

`FiraCode-Regular.ttf` is crates/tililix-render/tests/fonts/FiraCode-Regular.ttf;
`FiraCode-VF.ttf` is variable_ttf/FiraCode-VF.ttf of the Fira Code 6.2 release zip.
tests/fonts-catalog/MANIFEST.toml pins both inputs, and SHA256SUMS the outputs.
"""

import copy
import sys
from pathlib import Path

from fontTools import subset
from fontTools.ttLib import TTFont
from fontTools.ttLib.tables._c_m_a_p import CmapSubtable

ASCII = list(range(0x20, 0x7F))
POWERLINE = 0xE0B0  # Fira Code's own glyph: every fixture maps the probes to it
NERD_V3 = [0xE0B0, 0xE5FA, 0xF013, 0xF0001]
NERD_V2 = [0xE0B0, 0xE5FA, 0xF013, 0xF500]
NAME_IDS = (1, 2, 3, 4, 6, 16, 17, 21, 22, 25)


def subset_font(src: Path, keep_powerline: bool) -> TTFont:
    """ASCII (+ U+E0B0) of `src`, no layout features, every name kept."""
    font = TTFont(src, recalcTimestamp=False)
    options = subset.Options()
    options.layout_features = []
    options.name_IDs = ["*"]
    options.name_languages = ["*"]
    options.notdef_outline = True
    options.glyph_names = True
    options.hinting = False
    sub = subset.Subsetter(options)
    sub.populate(unicodes=ASCII + ([POWERLINE] if keep_powerline else []))
    sub.subset(font)
    return font


def set_cmap(font: TTFont, extra: list[int]) -> None:
    """Keeps ASCII; maps every `extra` codepoint to U+E0B0's glyph."""
    best = font.getBestCmap()
    glyph = best[POWERLINE]
    mapping = {cp: best[cp] for cp in ASCII}
    mapping.update({cp: glyph for cp in extra})
    bmp = {cp: g for cp, g in mapping.items() if cp <= 0xFFFF}
    t4 = CmapSubtable.newSubtable(4)
    t4.platformID, t4.platEncID, t4.language, t4.cmap = 3, 1, 0, bmp
    tables = [t4]
    if any(cp > 0xFFFF for cp in mapping):
        t12 = CmapSubtable.newSubtable(12)
        t12.platformID, t12.platEncID, t12.language = 3, 10, 0
        t12.format, t12.reserved, t12.length, t12.nGroups = 12, 0, 0, 0
        t12.cmap = dict(mapping)
        tables.append(t12)
    font["cmap"].tables = tables


def rename(font: TTFont, names: dict[int, str], weight: int, revision: float = 1.0) -> None:
    """Replaces the family/style/full/PostScript names; sets usWeightClass and fontRevision."""
    table = font["name"]
    for name_id in NAME_IDS:
        table.removeNames(nameID=name_id)
    family = names.get(16, names[1])
    style = names.get(17, names[2])
    defaults = {3: f"{family} {style};fixture", 4: f"{family} {style}",
                6: f"{family}-{style}".replace(" ", "")}
    for name_id, text in {**defaults, **names}.items():
        table.setName(text, name_id, 3, 1, 0x409)
    font["OS/2"].usWeightClass = weight
    font["head"].fontRevision = revision


def wide_glyph(font: TTFont, codepoint: int) -> None:
    """Maps `codepoint` to a copy of U+E0B0's glyph 1.5 cells wide: fontconfig then finds a
    second advance that is not 2:1 and reports the font proportional."""
    src = font.getBestCmap()[codepoint]
    new = "wide.icon"
    font["glyf"].glyphs[new] = copy.deepcopy(font["glyf"][src])
    advance, lsb = font["hmtx"][src]
    font["hmtx"][new] = (advance * 3 // 2, lsb)
    font.setGlyphOrder(font.getGlyphOrder() + [new])
    for table in font["cmap"].tables:
        if codepoint in table.cmap:
            table.cmap[codepoint] = new


def save(font: TTFont, out: Path, rel: str) -> None:
    """Writes `font` to `out/rel` and prints `rel`."""
    path = out / rel
    path.parent.mkdir(parents=True, exist_ok=True)
    font.save(path)
    print(rel)


def static(src: Path, names: dict[int, str], weight: int, extra: list[int],
           revision: float = 1.0) -> TTFont:
    """A renamed ASCII subset of `src` with `extra` codepoints mapped to its U+E0B0 glyph."""
    font = subset_font(src, keep_powerline=True)
    set_cmap(font, extra)
    rename(font, names, weight, revision)
    return font


def main() -> None:
    regular, variable, out = (Path(a) for a in sys.argv[1:4])
    out.mkdir(parents=True, exist_ok=True)
    reg = {2: "Regular"}
    plan = [
        ("TlxNerdFont-Regular.ttf", {1: "Tlx NF", 16: "Tlx Nerd Font", **reg}, 400, NERD_V3),
        ("TlxNerdFontMono-Regular.ttf", {1: "Tlx NFM", 16: "Tlx Nerd Font Mono", **reg}, 400, NERD_V3),
        ("TlxNerdFontPropo-Regular.ttf", {1: "Tlx NFP", 16: "Tlx Nerd Font Propo", **reg}, 400, NERD_V3),
        ("TlxNFMSemiLight-Regular.ttf", {1: "Tlx NFM SemiLight", **reg}, 350, NERD_V3),
        ("TlxSoloNerdFontPropo-Regular.ttf", {1: "Tlx Solo NFP", 16: "Tlx Solo Nerd Font Propo", **reg}, 400, NERD_V3),
        ("TlxLegacy-Regular.ttf", {1: "Tlx Legacy", **reg}, 400, []),
        ("TlxLegacyBook-Regular.ttf", {1: "Tlx Legacy Book", **reg}, 370, []),
        ("TlxLegacyMedium-Regular.ttf", {1: "Tlx Legacy Medium", **reg}, 400, []),
        ("TlxIosevka-Regular.ttf", {1: "Tlx Iosevka", **reg}, 400, []),
    ]
    for rel, names, weight, extra in plan:
        save(static(regular, names, weight, extra), out, rel)

    dup = static(regular, {1: "Tlx Dup", **reg}, 400, [], revision=1.0)
    save(dup, out, "TlxDup-Regular.ttf")
    book = static(regular, {1: "Tlx Dup", 16: "Tlx Dup", 17: "Book", **reg}, 400, [],
                  revision=2.0)
    save(book, out, "dup/TlxDup-Book.ttf")

    # fontconfig lists the older copy first but loads the newer one.
    old_twin = static(regular, {1: "Tlx Twin", **reg}, 400, [], revision=1.0)
    save(old_twin, out, "TlxTwin-Regular.ttf")
    new_twin = static(regular, {1: "Tlx Twin", **reg}, 400, NERD_V3, revision=2.0)
    save(new_twin, out, "twin/TlxTwin-Regular.ttf")

    v2 = static(regular, {1: "Tlx Iosevka Nerd Font", 16: "Tlx Iosevka Nerd Font",
                          21: "Tlx Iosevka", **reg}, 400, NERD_V2)
    wide_glyph(v2, 0xF013)
    save(v2, out, "TlxIosevkaNerdFont-Regular.ttf")

    zero = static(regular, {1: "Tlx Zero", **reg}, 400, [])
    i_glyph = zero.getBestCmap()[ord("i")]
    zero["hmtx"][i_glyph] = (0, zero["hmtx"][i_glyph][1])
    save(zero, out, "TlxZero-Regular.ttf")

    var = subset_font(variable, keep_powerline=False)
    table = var["name"]
    for record in list(table.names):
        text = record.toUnicode()
        # Family, unique, full and PostScript names (instance ones at 256+); the copyright,
        # trademark and licence records stay as they are.
        renamed = record.nameID in (1, 3, 4, 6, 16, 21, 25) or record.nameID >= 256
        if renamed and ("Fira Code" in text or "FiraCode" in text):
            record.string = text.replace("Fira Code", "Tlx Variable").replace("FiraCode", "TlxVariable")
    save(var, out, "TlxVariable.ttf")


if __name__ == "__main__":
    main()
