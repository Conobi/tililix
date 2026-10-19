"""Deterministic per-language typography for accepted translations (pure).

Models get spacing and apostrophes wrong in ways no retry fixes reliably, so
the rules of a language's GNOME catalogues are applied mechanically. Code
never changes: placeholders, brace escapes, backtick spans, markup tags,
entities, URLs and code-like tokens copied from the source (`mailto:`,
`#pragma`, `{scheme}:`) are masked before any rule runs.
"""

import re
from dataclasses import dataclass

NBSP = " "
_SPACE = "[   ]"
_PH_BASE, _CODE_BASE, _SLOTS = 0xE000, 0xF000, 0x800
_PH = f"[{chr(_PH_BASE)}-{chr(_PH_BASE + _SLOTS - 1)}]"
_CODE = f"[{chr(_CODE_BASE)}-{chr(_CODE_BASE + _SLOTS - 1)}]"
_PRIVATE_RE = re.compile("[-]")
_PLACEHOLDER_RE = re.compile(r"\{\{|\}\}|\{[A-Za-z_][A-Za-z0-9_]*\}")
_CODE_RES = (
    r"`[^`]*`",
    r"</?[A-Za-z][^<>]*>",
    r"&[A-Za-z#][A-Za-z0-9]*;",
    r"[A-Za-z][A-Za-z0-9+.-]*://\S+",
)
_SOURCE_STRIP = "“”\"‘’'«»()[],"
_CODE_CHARS = re.compile(r"[:/\\`#=@_]|\w\.\w|\(\)")
_PUNCT_RUN_RE = re.compile(f"({_SPACE}*)([;:?!]+)")
# After the mark when no space precedes it: the mark ends a word, it does not join two.
_AFTER_RE = re.compile(r"[\s»”)\]….,]")


@dataclass(frozen=True)
class Typography:
    """One language's rules: the space each mark wants before it, the space
    inside « », and the apostrophe written between letters."""

    space_before: dict[str, str]
    inside_guillemets: str
    apostrophe: str


# French follows gtk40, libadwaita, VTE, Nautilus and GNOME Terminal: a
# no-break space U+00A0 (not the narrow U+202F) before : ; ? ! and inside « »,
# and the typographic apostrophe.
RULES = {
    "fr": Typography({":": NBSP, ";": NBSP, "?": NBSP, "!": NBSP}, NBSP, "’"),
}


def _source_tokens(source: str) -> list[str]:
    """Code-like whitespace-separated tokens of the source, quotes and brackets
    stripped, longest first."""
    tokens = {t.strip(_SOURCE_STRIP) for t in source.split()}
    return sorted((t for t in tokens if t and _CODE_CHARS.search(t)), key=len, reverse=True)


def _mask(text: str, source: str) -> tuple[str, dict[int, list[str]]] | None:
    """`text` with every code span replaced by one private-use character (the
    placeholder range for `{name}` and brace escapes, the code range for the
    rest), and the spans by range base; None when there are too many to mask."""
    spans: dict[int, list[str]] = {_PH_BASE: [], _CODE_BASE: []}

    def keep(base: int):
        """A substitution storing the span under `base`."""
        def replace(match) -> str:
            if len(spans[base]) >= _SLOTS:
                raise OverflowError
            spans[base].append(match.group())
            return chr(base + len(spans[base]) - 1)
        return replace
    patterns = [*_CODE_RES, *map(re.escape, _source_tokens(source))]
    try:
        text = re.sub("|".join(patterns), keep(_CODE_BASE), text)
        text = _PLACEHOLDER_RE.sub(keep(_PH_BASE), text)
    except OverflowError:
        return None
    return text, spans


def _unmask(text: str, spans: dict[int, list[str]]) -> str:
    """Put the masked spans back."""
    def restore(match) -> str:
        point = ord(match.group())
        base = _PH_BASE if point < _CODE_BASE else _CODE_BASE
        return spans[base][point - base]
    return _PRIVATE_RE.sub(restore, text)


def _spaces(text: str, rules: Typography) -> str:
    """The space before each run of : ; ? ! (an existing space is normalised;
    a missing one is added only after a word, never after a placeholder or code
    token for `:`, and only when the run ends there)."""
    out, last = [], 0
    for match in _PUNCT_RUN_RE.finditer(text):
        start, spaces, marks = match.start(), match.group(1), match.group(2)
        before = text[start - 1] if start else ""
        after = text[match.end()] if match.end() < len(text) else ""
        if not before or before.isspace():
            continue
        if not spaces:
            ends = not after or _AFTER_RE.match(after)
            glued = re.match(f"[\\w)\\]»”’…]{'' if marks[0] == ':' else '|' + _PH + '|' + _CODE}", before)
            if not (ends and glued):
                continue
        out.append(text[last:start] + rules.space_before[marks[0]] + marks)
        last = match.end()
    return "".join(out) + text[last:]


def normalise(code: str, text: str, source: str = "") -> str:
    """`text` typeset by `code`'s rules; unchanged for a language without rules
    or a text that already holds private-use characters (they are the mask)."""
    rules = RULES.get(code)
    if rules is None or _PRIVATE_RE.search(text):
        return text
    masked = _mask(text, source)
    if masked is None:
        return text
    text, spans = masked
    text = _spaces(text, rules)
    inner = rules.inside_guillemets
    text = re.sub(f"«{_SPACE}*(?=[^\\s»])", "«" + inner, text)
    text = re.sub(f"(?<=[^\\s«]){_SPACE}*»", inner + "»", text)
    text = re.sub(f"(?<=[^\\W\\d_])'(?=_?[^\\W\\d_]|{_PH})", rules.apostrophe, text)
    return _unmask(text, spans)
