"""`check.py unmarked`: prose-looking string literals that no keyword marks."""

from __future__ import annotations

import re
from pathlib import Path

from .rustlex import cfg_test_ranges, code, in_ranges, lex_file, walk
from .sources import (
    GUI_CRATES,
    KEYWORDS,
    LOG_MACROS,
    Finding,
    allowed,
    annotation,
    comment_lines,
    gui_names_for,
    load_allowlist,
    load_gui_errors,
    rust_files,
)

SKIP_MACROS = LOG_MACROS | frozenset(
    {
        "panic",
        "unreachable",
        "todo",
        "unimplemented",
        "assert",
        "assert_eq",
        "assert_ne",
        "debug_assert",
        "debug_assert_eq",
        "debug_assert_ne",
        "concat",
        "include_str",
        "include_bytes",
        "env",
        "option_env",
        "compile_error",
    }
)
SKIP_METHODS = frozenset({"expect"})
_ID_LIKE = re.compile(r"[a-z0-9_.:/@#+\-]*")
_PATH_LIKE = re.compile(r"[~.]?/?[\w.@+\-]+(?:/[\w.@+\-]*)+")
_URL = re.compile(r"[a-z][a-z0-9+.\-]*://")
_FORMAT_HOLE = re.compile(r"\{\{|\}\}|\{[^{}]*\}")
_CAMEL_ID = re.compile(
    r"[A-Z][a-z0-9]+(?:[A-Z][a-z0-9]*)+"
)  # GObject/D-Bus names: TililixWindow
_CSS = re.compile(
    r"\{\{?\s*-{0,2}[a-z][a-z-]*\s*:"
)  # `{ color:` or `{{ --accent-bg-color:`


def looks_like_prose(value: str) -> bool:
    """The spec's heuristic: has letters, reads like words, is not an id/path/URL.

    "Identifier-like" also covers CamelCase type and D-Bus names and CSS
    rules, which the spec's lowercase id pattern misses.
    """
    if not re.search(r"[A-Za-z]", value):
        return False
    if _ID_LIKE.fullmatch(value) or _PATH_LIKE.fullmatch(value) or _URL.match(value):
        return False
    if _CAMEL_ID.fullmatch(value) or _CSS.search(value):
        return False
    if not re.search(r"[A-Za-z]", _FORMAT_HOLE.sub("", value)):
        return False
    return bool(
        re.match(r"[A-Z][a-z]", value) or re.search(r"[A-Za-z]+ [A-Za-z]+", value)
    )


def _attr_item(toks, located, idx: int) -> str | None:
    """Name of the enum/struct an `#[error(…)]` belongs to (enclosing body or next item)."""
    for frame in reversed(located[idx].frames):
        if frame.open == "{" and frame.item_kind in ("enum", "struct"):
            return frame.item
    for j in range(idx, min(idx + 400, len(toks) - 1)):
        if toks[j].text in ("enum", "struct") and toks[j + 1].kind == "ident":
            return toks[j + 1].text
    return None


def check_file(path: Path, rel: str, allow, gui_errors: set[str]) -> list[Finding]:
    """Findings for one file: unmarked prose, empty reasons, and `gettextrs::` use."""
    tokens = lex_file(path)
    comments = comment_lines(tokens)
    tests = cfg_test_ranges(tokens)
    located = walk(tokens)
    toks = code(tokens)
    findings: list[Finding] = []
    for loc in located:
        tok = loc.token
        if (
            tok.kind == "ident"
            and tok.text == "gettextrs"
            and loc.index + 1 < len(toks)
            and toks[loc.index + 1].text == "::"
        ):
            if not rel.startswith("crates/tililix-i18n/"):
                findings.append(
                    Finding(
                        rel,
                        tok.line,
                        "unmarked",
                        "gettextrs:: outside tililix-i18n; use tililix_i18n's wrappers",
                    )
                )
            continue
        if tok.kind != "str" or in_ranges(tok.line, tests):
            continue
        skip = False
        for frame in loc.frames:
            if frame.attribute:
                if (
                    frame.callee == "error"
                    and _attr_item(toks, located, loc.index) in gui_errors
                ):
                    continue  # a GUI-reaching enum must not keep #[error] prose
                skip = True
            elif (
                frame.callee in KEYWORDS
                and not frame.macro
                or frame.macro
                and frame.callee in SKIP_MACROS
                or frame.method
                and frame.callee in SKIP_METHODS
            ):
                skip = True
        if skip or not looks_like_prose(tok.value):
            continue
        reason = annotation(comments, tok.line, "i18n-ignore")
        if reason == "":
            findings.append(
                Finding(rel, tok.line, "unmarked", "i18n-ignore needs a reason")
            )
            continue
        if reason is not None or allowed(allow, rel, tok.value):
            continue
        shown = tok.value if len(tok.value) <= 60 else tok.value[:57] + "…"
        findings.append(
            Finding(
                rel, tok.line, "unmarked", f"unmarked GUI-looking literal {shown!r}"
            )
        )
    return findings


def run(root: Path, only: list[Path] | None = None) -> list[Finding]:
    """Runs the check over the four GUI crates (and `gettextrs::` over every crate)."""
    allow = load_allowlist(root / "scripts/i18n/unmarked-allow.toml")
    gui_errors = load_gui_errors(root / "scripts/i18n/gui-errors.toml")
    findings: list[Finding] = []
    for path in rust_files(root, GUI_CRATES, only):
        rel = path.relative_to(root).as_posix()
        findings.extend(check_file(path, rel, allow, gui_names_for(rel, gui_errors)))
    others = (
        tuple(
            d.name
            for d in sorted((root / "crates").iterdir())
            if d.is_dir() and d.name not in GUI_CRATES and d.name != "tililix-i18n"
        )
        if (root / "crates").is_dir()
        else ()
    )
    for path in rust_files(root, others, only, include_tests=True):
        rel = path.relative_to(root).as_posix()
        findings.extend(
            f for f in check_file(path, rel, [], set()) if "gettextrs" in f.message
        )
    return sorted(findings)
