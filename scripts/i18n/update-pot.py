#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.12"
# dependencies = []
# ///
"""Regenerate po/tililix.pot from the sources and merge it into every po/<lang>.po.

The pot is rewritten only when something other than POT-Creation-Date
changed. Each po is merged under its per-language lock
(target/i18n/locks/<lang>.lock), which translate.py takes too.

Usage: scripts/i18n/update-pot.py [--check]
  --check  compare the pot only, write nothing; exit 1 when it is stale.
"""

import argparse
import fcntl
import subprocess
import sys
import tempfile
from contextlib import ExitStack
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))

from i18nlib.codes import CodeError, checked_code  # noqa: E402
from i18nlib.files import write_atomically  # noqa: E402

ROOT = Path(__file__).resolve().parents[2]
POT = Path("po/tililix.pot")
DESKTOP = Path("data/bi.cono.tililix.Tililix.desktop")
NAUTILUS = Path("data/nautilus/tililix.py")
CRATES = ["tililix-core", "tililix-render", "tililix-pty", "tililix-gtk", "tililix-i18n"]
KEYWORDS = [
    "gettext", "pgettext:1c,2", "ngettext:1,2", "npgettext:1c,2,3",
    "gettext_f", "pgettext_f:1c,2", "ngettext_f:1,2", "npgettext_f:1c,2,3",
    "gettext_in:2", "gettext_in_f:2", "ngettext_in_f:2,3",
    "gettext_noop", "pgettext_noop:1c,2",
]


def rust_sources() -> list[Path]:
    """Every src/**/*.rs of the translated crates, sorted, tests excluded."""
    files = []
    for crate in CRATES:
        for path in (ROOT / "crates" / crate / "src").rglob("*.rs"):
            rel = path.relative_to(ROOT)
            if path.name == "tests.rs" or {"tests", "benches"} & set(rel.parts):
                continue
            files.append(rel)
    return sorted(files)


def run(argv: list[str]) -> None:
    """Run a gettext tool from the repository root; its errors go to stderr."""
    subprocess.run(argv, cwd=ROOT, check=True)


def build_pot(dest: Path) -> None:
    """Extract the Rust, desktop and Files-extension strings into one template at `dest`."""
    with tempfile.TemporaryDirectory() as tmp:
        rust, desktop = Path(tmp, "rust.pot"), Path(tmp, "desktop.pot")
        run([
            "xgettext", "--language=Rust", "--from-code=UTF-8",
            "--add-comments=Translators:", "--package-name=tililix",
            "--sort-by-file", "-k", *(f"-k{k}" for k in KEYWORDS),
            "-o", str(rust), *map(str, rust_sources()),
        ])
        run([
            "xgettext", "--language=Desktop", "-k", "-kGenericName", "-kComment",
            "-kKeywords", "--add-comments=Translators:", "-o", str(desktop), str(DESKTOP),
        ])
        nautilus = Path(tmp, "nautilus.pot")
        run([
            "xgettext", "--language=Python", "--from-code=UTF-8", "--add-comments=Translators:",
            "--package-name=tililix", "-kpgettext:1c,2", "-o", str(nautilus), str(NAUTILUS),
        ])
        run(["msgcat", "--use-first", "-o", str(dest), str(rust), str(desktop), str(nautilus)])


def without_date(text: str) -> str:
    """The template minus its POT-Creation-Date line."""
    return "".join(
        line for line in text.splitlines(keepends=True)
        if not line.startswith('"POT-Creation-Date:')
    )


def po_files() -> list[Path]:
    """po/*.po, each named by a whole language code (`checked_code`)."""
    files = sorted((ROOT / "po").glob("*.po"))
    for po in files:
        try:
            checked_code(po.stem)
        except CodeError:
            sys.exit(f"update-pot: {po.name!r}: not a language code")
    return files


def merge(po: Path, locks: ExitStack) -> None:
    """msgmerge `po` against the pot under its language lock.

    Without fuzzy matching: a guess borrowed from a different string would
    reach the translator as the previous translation and mislead it, while a
    new or changed msgid is simply retranslated with its own notes.
    """
    lock_dir = ROOT / "target/i18n/locks"
    lock_dir.mkdir(parents=True, exist_ok=True)
    lock = locks.enter_context(open(lock_dir / f"{po.stem}.lock", "w"))
    fcntl.flock(lock, fcntl.LOCK_EX)
    for stale in po.parent.glob(f".{po.stem}.po.tmp.*"):
        stale.unlink()
    run([
        "msgmerge", "--update", "--previous", "--no-fuzzy-matching", "--backup=none", "--quiet",
        str(po.relative_to(ROOT)), str(POT),
    ])


def main() -> int:
    """Regenerate the pot and merge it into every po; with --check, only report a stale pot (exit 1)."""
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--check", action="store_true", help="compare only, write nothing")
    args = parser.parse_args()

    current = ROOT / POT
    with tempfile.TemporaryDirectory() as tmp:
        fresh = Path(tmp, "tililix.pot")
        build_pot(fresh)
        old = current.read_text(encoding="utf-8") if current.exists() else ""
        new = fresh.read_text(encoding="utf-8")
        stale = without_date(old) != without_date(new)
        if args.check:
            if stale:
                print(f"update-pot: {POT} is stale; run scripts/i18n/update-pot.py", file=sys.stderr)
            return 1 if stale else 0
        if stale:
            current.parent.mkdir(exist_ok=True)
            write_atomically(current, new)
    with ExitStack() as locks:
        for po in po_files():
            merge(po, locks)
    return 0


if __name__ == "__main__":
    sys.exit(main())
