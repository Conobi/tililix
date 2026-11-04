#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.12"
# dependencies = ["polib"]
# ///
"""Packaging into a prefix: every po/*.po → DIR/<lang>/LC_MESSAGES/tililix.mo plus en
(`--dest`), and/or the translated desktop file (`--desktop`).

Fails hard (exit 1) on any rejected po, a missing gettext tool, or a desktop
file without translations; usage errors (including neither option) exit 2.
Never point `--dest` at `target/share/locale`: cargo-built binaries would read
it, a debug build before its own, always fresher, `$OUT_DIR/locale`.
"""

from __future__ import annotations

import argparse
import shutil
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))

from i18nlib.build_mo import TOOLS, BuildError, build_desktop, compile_catalogues  # noqa: E402

ROOT = Path(__file__).resolve().parents[2]
DESKTOP = ROOT / "data" / "bi.cono.tililix.Tililix.desktop"


def main(argv: list[str] | None = None) -> int:
    """CLI entry point; see the module docstring."""
    parser = argparse.ArgumentParser(description="Compile Tililix's catalogues for packaging.")
    parser.add_argument("--dest", type=Path, help="locale dir, e.g. <prefix>/share/locale")
    parser.add_argument("--desktop", type=Path, help="write the translated desktop file here")
    args = parser.parse_args(argv)
    if args.dest is None and args.desktop is None:
        parser.error("give --dest, --desktop or both")
    needed = TOOLS if args.dest is not None else ("msgfmt",)  # --desktop alone needs only msgfmt
    missing = [tool for tool in needed if shutil.which(tool) is None]
    if missing:
        print(f"build-mo: gettext tools not found: {', '.join(missing)}", file=sys.stderr)
        return 1
    try:
        if args.dest is not None:
            codes = compile_catalogues(ROOT / "po", ROOT / "po" / "tililix.pot",
                                       ROOT / "scripts" / "i18n" / "en-identity.sh", args.dest)
            print(f"build-mo: {len(codes)} languages and en in {args.dest}")
        if args.desktop is not None:
            build_desktop(ROOT / "po", DESKTOP, args.desktop)
            print(f"build-mo: desktop file {args.desktop}")
    except BuildError as error:
        print(f"build-mo: {error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
