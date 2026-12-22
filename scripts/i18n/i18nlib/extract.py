"""Extraction: the Rust, desktop and Files-extension strings of a source tree as one template."""

import subprocess
import tempfile
from pathlib import Path

DESKTOP = Path("data/bi.cono.tililix.Tililix.desktop")
NAUTILUS = Path("data/nautilus/tililix.py")
CRATES = ["tililix-core", "tililix-render", "tililix-pty", "tililix-gtk", "tililix-i18n"]
KEYWORDS = [
    "gettext", "pgettext:1c,2", "ngettext:1,2", "npgettext:1c,2,3",
    "gettext_f", "pgettext_f:1c,2", "ngettext_f:1,2", "npgettext_f:1c,2,3",
    "gettext_in:2", "gettext_in_f:2", "ngettext_in_f:2,3",
    "gettext_noop", "pgettext_noop:1c,2",
]


def rust_sources(root: Path) -> list[Path]:
    """Every src/**/*.rs of the translated crates, relative to `root`, sorted, tests excluded."""
    files = []
    for crate in CRATES:
        for path in (root / "crates" / crate / "src").rglob("*.rs"):
            rel = path.relative_to(root)
            if path.name == "tests.rs" or {"tests", "benches"} & set(rel.parts):
                continue
            files.append(rel)
    return sorted(files)


def build_pot(root: Path, dest: Path, lines: bool = False) -> None:
    """Extract `root`'s strings into one template at `dest`.

    References name the file only, so moving code never changes a catalogue;
    `lines` keeps line numbers, for the checks that look a call up in the source.
    """
    def run(argv: list[str]) -> None:
        """Run a gettext tool from `root`; its errors go to stderr."""
        subprocess.run(argv, cwd=root, check=True)

    with tempfile.TemporaryDirectory() as tmp:
        rust, desktop, nautilus = (Path(tmp, f"{name}.pot") for name in ("rust", "desktop", "nautilus"))
        run([
            "xgettext", "--language=Rust", "--from-code=UTF-8",
            "--add-comments=Translators:", "--package-name=tililix",
            "--sort-by-file", "-k", *(f"-k{k}" for k in KEYWORDS),
            "-o", str(rust), *map(str, rust_sources(root)),
        ])
        run([
            "xgettext", "--language=Desktop", "-k", "-kGenericName", "-kComment",
            "-kKeywords", "--add-comments=Translators:", "-o", str(desktop), str(DESKTOP),
        ])
        run([
            "xgettext", "--language=Python", "--from-code=UTF-8", "--add-comments=Translators:",
            "--package-name=tililix", "-kpgettext:1c,2", "-o", str(nautilus), str(NAUTILUS),
        ])
        location = "--add-location=full" if lines else "--add-location=file"
        run(["msgcat", "--use-first", location, "-o", str(dest), str(rust), str(desktop), str(nautilus)])
