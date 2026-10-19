"""`check.py env`: no locale variable is ever mutated; `init` runs only in `launch`."""

from __future__ import annotations

import re
from pathlib import Path

from .rustlex import code, lex_file, walk
from .sources import Finding

LOCALE_KEY = re.compile(r"^(?:LANG|LANGUAGE|LC_[A-Z_]+)$")
MUTATORS = frozenset(
    {"set_var", "remove_var", "setenv", "unsetenv", "env", "env_remove"}
)
INIT_FNS = frozenset({"init", "init_with"})


def _all_rust(root: Path) -> list[Path]:
    """Every `.rs` under `crates/`, the ghostty submodule excluded."""
    base = root / "crates"
    return sorted(
        p
        for p in base.rglob("*.rs")
        if "/ghostty/" not in p.as_posix() and "/target/" not in p.as_posix()
    )


def _locale_consts(toks) -> set[str]:
    """Names of `const NAME: &str = "LANG…"` items in one file."""
    names = set()
    for i in range(len(toks) - 6):
        if toks[i].text in ("const", "static") and toks[i + 1].kind == "ident":
            j = i + 2
            while j < len(toks) and toks[j].text not in ("=", ";"):
                j += 1
            if (
                j + 1 < len(toks)
                and toks[j].text == "="
                and toks[j + 1].kind == "str"
                and LOCALE_KEY.match(toks[j + 1].value)
            ):
                names.add(toks[i + 1].text)
    return names


def _imports_i18n_init(toks) -> bool:
    """Whether the file brings tililix_i18n's `init`/`init_with` in scope unqualified."""
    for i, t in enumerate(toks):
        if t.text == "tililix_i18n" and i >= 1 and toks[i - 1].text == "use":
            j = i
            while j < len(toks) and toks[j].text != ";":
                if toks[j].text in INIT_FNS or toks[j].text == "*":
                    return True
                j += 1
    return False


def _enclosing_fn(located, i: int) -> str | None:
    """Name of the innermost function whose body holds token i."""
    for frame in reversed(located[i].frames):
        if frame.open == "{" and frame.item_kind == "fn":
            return frame.item
    return None


def check_file(path: Path, rel: str) -> list[Finding]:
    """Findings for one file."""
    tokens = lex_file(path)
    toks = code(tokens)
    located = walk(tokens)
    consts = _locale_consts(toks)
    out: list[Finding] = []
    exempt_env = rel.startswith(
        "crates/tililix-i18n/tests/"
    )  # the harness sets a *child's* env
    unqualified_init = _imports_i18n_init(toks)
    for i in range(len(toks) - 2):
        t = toks[i]
        if t.kind != "ident" or toks[i + 1].text != "(":
            continue
        if t.text in MUTATORS and not exempt_env:
            arg = toks[i + 2]
            if (
                arg.kind == "str" and LOCALE_KEY.match(arg.value)
            ) or arg.text in consts:
                out.append(
                    Finding(
                        rel,
                        t.line,
                        "env",
                        f"{t.text}({arg.text}) changes a locale variable; the environment is never mutated",
                    )
                )
        if t.text in INIT_FNS:
            qualified = (
                i >= 2
                and toks[i - 1].text == "::"
                and toks[i - 2].text == "tililix_i18n"
            )
            if not (qualified or unqualified_init):
                continue
            if rel.startswith("crates/tililix-i18n/"):
                continue  # the crate itself and its tests
            if (
                rel == "crates/tililix-gtk/src/main.rs"
                and _enclosing_fn(located, i) == "launch"
            ):
                continue
            out.append(
                Finding(
                    rel,
                    t.line,
                    "env",
                    f"tililix_i18n::{t.text} called outside main.rs::launch",
                )
            )
    return out


def run(root: Path, only: list[Path] | None = None) -> list[Finding]:
    """Runs the check over every Rust file under `crates/`."""
    files = _all_rust(root)
    if only is not None:
        wanted = {p.resolve() for p in only}
        files = [f for f in files if f.resolve() in wanted]
    findings: list[Finding] = []
    for path in files:
        findings.extend(check_file(path, path.relative_to(root).as_posix()))
    return sorted(findings)
