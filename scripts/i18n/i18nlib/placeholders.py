"""Placeholder scanning that mirrors `tililix_i18n::fill`'s one-pass grammar.

`{{`/`}}` are escapes, `{name}` is a placeholder, and any other brace is text
`fill` copies verbatim; the pipeline treats those as errors in msgids and
translations, so they are reported as `stray`.
"""

import re
from dataclasses import dataclass

NAME_RE = re.compile(r"[A-Za-z_][A-Za-z0-9_]*")
_STRAY_SPAN = 16  # longest `{…}` quoted whole in a stray report


@dataclass(frozen=True)
class Scan:
    """Placeholder names in order of appearance (repeats kept) and stray brace text."""

    names: tuple[str, ...]
    stray: tuple[str, ...]


def scan(text: str) -> Scan:
    """Tokenise `text` left to right exactly like `fill` does."""
    names: list[str] = []
    stray: list[str] = []
    i, end = 0, len(text)
    while i < end:
        char = text[i]
        if char == "{":
            if text.startswith("{{", i):
                i += 2
                continue
            match = NAME_RE.match(text, i + 1)
            if match and match.end() < end and text[match.end()] == "}":
                names.append(match.group())
                i = match.end() + 1
                continue
            close = text.find("}", i + 1, i + _STRAY_SPAN)
            if close != -1 and "{" not in text[i + 1 : close]:
                stray.append(text[i : close + 1])
                i = close + 1
            else:
                stray.append("{")
                i += 1
            continue
        if char == "}":
            if text.startswith("}}", i):
                i += 2
                continue
            stray.append("}")
        i += 1
    return Scan(tuple(names), tuple(stray))


def names_of(*texts: str | None) -> set[str]:
    """Union of the placeholder names used in `texts` (None entries skipped)."""
    return {name for text in texts if text for name in scan(text).names}


def escape(text: str) -> str:
    """Make `text` literal for `fill` by doubling every brace."""
    return text.replace("{", "{{").replace("}", "}}")


def strip_placeholders(text: str) -> str:
    """Remove `{name}` tokens and brace escapes, leaving the prose around them."""
    out, i = [], 0
    for match in re.finditer(r"\{\{|\}\}|\{[A-Za-z_][A-Za-z0-9_]*\}", text):
        out.append(text[i : match.start()])
        out.append(" " if match.group().startswith("{") and len(match.group()) > 2 else "")
        i = match.end()
    out.append(text[i:])
    return "".join(out)
