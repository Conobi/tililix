#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.12"
# dependencies = ["polib"]
# ///
"""Writes the en@pseudo catalogue where the UI tests' release binary will find it.

Never under po/. The catalogue goes into tililix-gtk's `$OUT_DIR/locale` of
the release build, found from cargo's JSON messages. A release binary never
reads that dir itself: scripts/ui-test.sh copies it into the private prefix it
stages for the binary (`bin/tililix` next to `share/locale`). Run straight
from the target dir, the binary reads the exe-relative `<target>/share/locale`
and the build-time prefix only. Nothing in the repo installs catalogues in the
former, but if it holds some (a manual `build-mo.py --dest` there), the
catalogue is written there too. A tililix.mo installed under the build-time
prefix is refused. The outcome goes to `<target>/i18n/pseudo.json` for the UI
tests. Exit 0, or 2 on any failure.
"""

from __future__ import annotations

import argparse
import json
import os
import re
import shutil
import subprocess
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))

import polib  # noqa: E402

from i18nlib.pofile import MSGFMT_CHECKS  # noqa: E402
from i18nlib.pseudo import LOCALE, STYLES, pseudo_catalogue  # noqa: E402

ROOT = Path(__file__).resolve().parents[2]
GTK_PACKAGE = re.compile(r"(^|[/ #])tililix-gtk([#@ ]|$)")


class PseudoError(Exception):
    """A step failed; the message says which and what to do."""


def target_dir() -> Path:
    """Cargo's target dir: `$CARGO_TARGET_DIR`, else `<repo>/target`."""
    return Path(os.environ.get("CARGO_TARGET_DIR", ROOT / "target"))


def release_out_dir() -> Path:
    """Builds the release binary; returns tililix-gtk's build-script OUT_DIR."""
    proc = subprocess.run(
        ["cargo", "build", "--release", "--message-format=json"],
        cwd=ROOT, stdout=subprocess.PIPE, text=True, check=False,
    )
    if proc.returncode != 0:
        raise PseudoError("cargo build --release failed (is Zig 0.16 on PATH?)")
    out_dir = None
    for line in proc.stdout.splitlines():
        try:
            message = json.loads(line)
        except json.JSONDecodeError:
            continue
        if message.get("reason") == "build-script-executed" and GTK_PACKAGE.search(message.get("package_id", "")):
            out_dir = Path(message["out_dir"])
    if out_dir is None:
        raise PseudoError("cargo reported no build script for tililix-gtk")
    return out_dir


def has_catalogue(directory: Path) -> bool:
    """The binary's own test: some `<entry>/LC_MESSAGES/tililix.mo` exists."""
    if not directory.is_dir():
        return False
    return any((entry / "LC_MESSAGES" / "tililix.mo").is_file() for entry in directory.iterdir())


def destinations(dev: Path) -> tuple[list[Path], Path]:
    """(dirs to write, dir holding the catalogue the binary loads): `dev`, staged by
    scripts/ui-test.sh, plus `<target>/share/locale` when it holds catalogues, which the
    binary then reads run from the target dir."""
    exe_relative = target_dir() / "share" / "locale"
    prefix = Path(os.environ.get("TILILIX_LOCALEDIR", "/usr/share/locale"))
    if has_catalogue(exe_relative):
        return [dev, exe_relative], exe_relative
    if has_catalogue(prefix):
        raise PseudoError(
            f"{prefix} holds an installed tililix.mo, which the binary reads before the dev dir; "
            "remove that install and retry"
        )
    return [dev], dev


def compile_into(po_path: Path, directories: list[Path]) -> list[Path]:
    """`msgfmt` with MSGFMT_CHECKS of `po_path` into `<dir>/en@pseudo/LC_MESSAGES/tililix.mo`."""
    written = []
    env = {**os.environ, "LC_ALL": "C", "LANGUAGE": ""}
    for directory in directories:
        out = directory / LOCALE / "LC_MESSAGES" / "tililix.mo"
        out.parent.mkdir(parents=True, exist_ok=True)
        tmp = out.with_name(f".tililix.mo.tmp.{os.getpid()}")
        proc = subprocess.run(
            ["msgfmt", *MSGFMT_CHECKS, "-o", str(tmp), str(po_path)],
            capture_output=True, text=True, check=False, env=env,
        )
        if proc.returncode != 0:
            tmp.unlink(missing_ok=True)
            raise PseudoError(f"msgfmt rejected {po_path}:\n{proc.stderr.strip()}")
        os.replace(tmp, out)
        written.append(out)
    return written


def main(argv: list[str] | None = None) -> int:
    """CLI entry point; see the module docstring."""
    parser = argparse.ArgumentParser(description="Write the en@pseudo catalogue for the release build.")
    parser.add_argument("--style", choices=STYLES, default="accents")
    args = parser.parse_args(argv)
    if shutil.which("msgfmt") is None:
        print("pseudo: msgfmt not found: install gettext", file=sys.stderr)
        return 2
    work = target_dir() / "i18n"
    try:
        dev = release_out_dir() / "locale"
        directories, active = destinations(dev)
        work.mkdir(parents=True, exist_ok=True)
        po_path = work / f"{LOCALE}.po"
        pseudo_catalogue(polib.pofile(str(ROOT / "po" / "tililix.pot")), args.style).save(str(po_path))
        written = compile_into(po_path, directories)
    except PseudoError as error:
        print(f"pseudo: {error}", file=sys.stderr)
        return 2
    info = {
        "locale": LOCALE,
        "style": args.style,
        "dev_locale_dir": str(dev),
        "active_locale_dir": str(active),
        "written": [str(path) for path in written],
        "binary": str(target_dir() / "release" / "tililix"),
    }
    (work / "pseudo.json").write_text(json.dumps(info, indent=2) + "\n", encoding="utf-8")
    print(f"pseudo: wrote {', '.join(map(str, written))}")
    print(f"pseudo: run with LANGUAGE={LOCALE} LANG=en_US.UTF-8 and LC_ALL unset")
    return 0


if __name__ == "__main__":
    sys.exit(main())
