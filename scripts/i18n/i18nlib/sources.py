"""Source-file selection and findings shared by the check modules."""

from __future__ import annotations

import fnmatch
import re
import tomllib
from dataclasses import dataclass
from pathlib import Path

from .rustlex import Token

GUI_CRATES = ("tililix-gtk", "tililix-core", "tililix-render", "tililix-pty")
KEYWORDS = frozenset(
    {
        "gettext",
        "pgettext",
        "ngettext",
        "npgettext",
        "gettext_f",
        "pgettext_f",
        "ngettext_f",
        "npgettext_f",
        "gettext_in",
        "gettext_in_f",
        "ngettext_in_f",
        "gettext_noop",
        "pgettext_noop",
    }
)
FORMAT_KEYWORDS = frozenset(k for k in KEYWORDS if k.endswith("_f"))
LOG_MACROS = frozenset({"trace", "debug", "info", "warn", "error", "log"})
FORMAT_MACROS = frozenset(
    {
        "format",
        "format_args",
        "write",
        "writeln",
        "print",
        "println",
        "eprint",
        "eprintln",
    }
)


@dataclass(frozen=True, order=True)
class Finding:
    """One problem a check reports; sorts by path, then line."""

    path: str
    line: int
    check: str
    message: str

    def __str__(self) -> str:
        return f"{self.path}:{self.line}: [{self.check}] {self.message}"


def is_test_path(rel: str) -> bool:
    """Files that only build under `cfg(test)` by convention, or integration tests."""
    parts = rel.split("/")
    return parts[-1] == "tests.rs" or "tests" in parts[:-1] or "benches" in parts[:-1]


def rust_files(
    root: Path,
    crates: tuple[str, ...],
    only: list[Path] | None,
    *,
    include_tests: bool = False,
) -> list[Path]:
    """`crates/<crate>/src/**/*.rs`, sorted; `only` restricts to those files."""
    files: list[Path] = []
    for crate in crates:
        base = root / "crates" / crate / "src"
        if base.is_dir():
            files.extend(base.rglob("*.rs"))
    files = sorted(set(files))
    if not include_tests:
        files = [f for f in files if not is_test_path(f.relative_to(root).as_posix())]
    if only is not None:
        wanted = {p.resolve() for p in only}
        files = [f for f in files if f.resolve() in wanted]
    return files


def comment_lines(tokens: list[Token]) -> dict[int, list[str]]:
    """Comment texts by every line they cover."""
    out: dict[int, list[str]] = {}
    for t in tokens:
        if t.kind == "comment":
            for line in range(t.line, t.end_line + 1):
                out.setdefault(line, []).append(t.text)
    return out


def annotation(comments: dict[int, list[str]], line: int, tag: str) -> str | None:
    """The reason of a `// <tag>: reason` comment on `line` or the line above.

    Returns "" when the tag is present with an empty reason (callers reject it).
    """
    pattern = re.compile(re.escape(tag) + r":[ \t]*(.*)")
    for ln in (line, line - 1):
        for text in comments.get(ln, []):
            m = pattern.search(text)
            if m:
                return m.group(1).strip().rstrip("*/").strip()
    return None


@dataclass(frozen=True)
class AllowRule:
    """One `[[allow]]` entry of `unmarked-allow.toml`."""

    path: str
    pattern: re.Pattern[str]
    reason: str


def load_allowlist(path: Path) -> list[AllowRule]:
    """`[[allow]]` entries with a glob `path`, a regex `pattern` and a non-empty `reason`."""
    data = tomllib.loads(path.read_text(encoding="utf-8")) if path.exists() else {}
    rules = []
    for i, entry in enumerate(data.get("allow", [])):
        unknown = set(entry) - {"path", "pattern", "reason"}
        if unknown or not str(entry.get("reason", "")).strip() or "path" not in entry:
            raise ValueError(
                f"{path}: allow entry {i + 1} needs path and reason, no other keys"
            )
        rules.append(
            AllowRule(
                entry["path"], re.compile(entry.get("pattern", ".*")), entry["reason"]
            )
        )
    return rules


def allowed(rules: list[AllowRule], rel: str, value: str) -> bool:
    """Whether an allowlist rule covers this literal (`**` and `*` both cross `/`)."""
    return any(
        fnmatch.fnmatchcase(rel, r.path) and r.pattern.search(value) for r in rules
    )


@dataclass(frozen=True)
class GuiError:
    """A GUI-reaching error type: where it is defined, and files where its name means another type."""

    path: str
    not_in: tuple[str, ...] = ()


def load_gui_errors(path: Path) -> dict[str, GuiError]:
    """GUI-reaching error types from `gui-errors.toml` (`[[type]]` name, path, optional not_in globs)."""
    data = tomllib.loads(path.read_text(encoding="utf-8")) if path.exists() else {}
    out: dict[str, GuiError] = {}
    for i, entry in enumerate(data.get("type", [])):
        if not {"name", "path"} <= set(entry) <= {"name", "path", "not_in"}:
            raise ValueError(
                f"{path}: type entry {i + 1} needs name and path (and optionally not_in)"
            )
        out[entry["name"]] = GuiError(entry["path"], tuple(entry.get("not_in", ())))
    return out


def gui_names_for(rel: str, gui: dict[str, GuiError]) -> set[str]:
    """The GUI-reaching type names that mean the listed type inside file `rel`."""
    return {
        n
        for n, t in gui.items()
        if not any(fnmatch.fnmatchcase(rel, g) for g in t.not_in)
    }
