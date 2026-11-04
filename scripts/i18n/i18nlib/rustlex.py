"""A small Rust lexer for the i18n source checks.

Not a parser: it yields tokens with positions and keeps comments, which the
checks need for `// i18n-ignore:`-style annotations. It understands nested
block comments, raw strings (`r#"…"#`), byte/C strings, char literals versus
lifetimes, and string continuation escapes, which is what a naive regex gets
wrong.
"""

from __future__ import annotations

import re
from dataclasses import dataclass, field
from pathlib import Path

_IDENT = re.compile(r"[A-Za-z_][A-Za-z0-9_]*")
_NUMBER = re.compile(r"[0-9][0-9A-Za-z_]*(?:\.[0-9][0-9A-Za-z_]*)?")
_ESCAPES = {"n": "\n", "t": "\t", "r": "\r", "0": "\0", "\\": "\\", "'": "'", '"': '"'}
_RAW_START = re.compile(r'(?:br|cr|r)(#*)"')
_TWO_CHAR_PUNCT = ("::", "=>", "->", "==", "!=", "<=", ">=", "&&", "||", "..")


@dataclass(frozen=True)
class Token:
    """One lexeme. `value` is the decoded text for strings, the text otherwise."""

    kind: str  # "str", "char", "ident", "num", "punct", "comment", "lifetime"
    text: str
    value: str
    line: int
    end_line: int


@dataclass
class Frame:
    """An open bracket and what it belongs to, derived from the tokens before it."""

    open: str
    callee: (
        str | None
    )  # `gettext`, `warn` (macro), `expect` (method), `error` (attribute)
    macro: bool
    method: bool
    attribute: bool
    item: str | None = (
        None  # `enum`/`struct`/`fn` name for a `{` that opens an item body
    )
    item_kind: str | None = None
    start: int = 0  # code-token index of the bracket
    end: int = -1  # code-token index of the matching close bracket (-1: unclosed)


def _decode(body: str) -> str:
    """Decodes the escapes of a non-raw string body (best effort, never raises)."""
    out: list[str] = []
    i = 0
    while i < len(body):
        c = body[i]
        if c != "\\" or i + 1 >= len(body):
            out.append(c)
            i += 1
            continue
        nxt = body[i + 1]
        if nxt == "\n":  # line continuation: skip the newline and leading whitespace
            i += 2
            while i < len(body) and body[i] in " \t\r\n":
                i += 1
        elif nxt == "u" and body[i + 2 : i + 3] == "{":
            end = body.find("}", i + 3)
            try:
                out.append(chr(int(body[i + 3 : end], 16)))
            except ValueError:
                out.append("�")
            i = end + 1
        elif nxt == "x":
            try:
                out.append(chr(int(body[i + 2 : i + 4], 16)))
            except ValueError:
                out.append("�")
            i += 4
        else:
            out.append(_ESCAPES.get(nxt, nxt))
            i += 2
    return "".join(out)


def tokenize(src: str) -> list[Token]:
    """Splits Rust source into tokens; unterminated constructs end at EOF."""
    toks: list[Token] = []
    i, line, n = 0, 1, len(src)

    def add(kind: str, start: int, end: int, value: str | None = None) -> None:
        nonlocal line
        text = src[start:end]
        end_line = line + text.count("\n")
        toks.append(Token(kind, text, text if value is None else value, line, end_line))
        line = end_line

    while i < n:
        c = src[i]
        if c == "\n":
            line += 1
            i += 1
        elif c.isspace():
            i += 1
        elif src.startswith("//", i):
            end = src.find("\n", i)
            end = n if end < 0 else end
            add("comment", i, end)
            i = end
        elif src.startswith("/*", i):
            depth, j = 1, i + 2
            while j < n and depth:
                if src.startswith("/*", j):
                    depth, j = depth + 1, j + 2
                elif src.startswith("*/", j):
                    depth, j = depth - 1, j + 2
                else:
                    j += 1
            add("comment", i, j)
            i = j
        elif (m := _RAW_START.match(src, i)) and (
            i == 0 or not (src[i - 1].isalnum() or src[i - 1] == "_")
        ):
            hashes = m.group(1)
            close = '"' + hashes
            body_start = m.end()
            end = src.find(close, body_start)
            end = n if end < 0 else end
            add("str", i, min(n, end + len(close)), src[body_start:end])
            i = min(n, end + len(close))
        elif c == '"' or (
            c in "bc"
            and src.startswith('"', i + 1)
            and (i == 0 or not (src[i - 1].isalnum() or src[i - 1] == "_"))
        ):
            q = i if c == '"' else i + 1
            j = q + 1
            while j < n and src[j] != '"':
                j += 2 if src[j] == "\\" else 1
            add("str", i, min(n, j + 1), _decode(src[q + 1 : j]))
            i = min(n, j + 1)
        elif c == "'" or (c == "b" and src.startswith("'", i + 1)):
            q = i if c == "'" else i + 1
            if src.startswith("\\", q + 1):
                j = q + 2
                while j < n and src[j] != "'":
                    j += 1
                add("char", i, j + 1, _decode(src[q + 1 : j]))
                i = j + 1
            elif q + 2 < n and src[q + 2] == "'":
                add("char", i, q + 3, src[q + 1])
                i = q + 3
            else:
                m = _IDENT.match(src, q + 1)
                end = m.end() if m else q + 1
                add("lifetime", i, end)
                i = end
        elif m := _IDENT.match(src, i):
            add("ident", i, m.end())
            i = m.end()
        elif m := _NUMBER.match(src, i):
            add("num", i, m.end())
            i = m.end()
        else:
            two = src[i : i + 2]
            if two in _TWO_CHAR_PUNCT:
                add("punct", i, i + 2)
                i += 2
            else:
                add("punct", i, i + 1)
                i += 1
    return toks


def code(tokens: list[Token]) -> list[Token]:
    """The tokens without comments."""
    return [t for t in tokens if t.kind != "comment"]


_CLOSE = {"(": ")", "[": "]", "{": "}"}


def _frame_for(
    toks: list[Token], i: int, pending_item: tuple[str, str] | None
) -> Frame:
    """Describes the bracket at `toks[i]` from the tokens just before it."""
    tok = toks[i]
    prev = toks[i - 1] if i >= 1 else None
    callee, macro, method, attribute = None, False, False, False
    if tok.text == "(" and prev is not None:
        if prev.kind == "ident":
            callee = prev.text
            before = toks[i - 2] if i >= 2 else None
            method = before is not None and before.text == "."
            attribute = (
                before is not None
                and before.text == "["
                and i >= 3
                and toks[i - 3].text == "#"
            )
        elif prev.text == "!" and i >= 2 and toks[i - 2].kind == "ident":
            callee, macro = toks[i - 2].text, True
    elif (
        tok.text == "["
        and prev is not None
        and (
            prev.text == "#"
            or (prev.text == "!" and i >= 2 and toks[i - 2].text == "#")
        )
    ):
        attribute = True
        nxt = toks[i + 1] if i + 1 < len(toks) else None
        callee = nxt.text if nxt is not None and nxt.kind == "ident" else None
    elif (
        tok.text in "[{"
        and prev is not None
        and prev.text == "!"
        and i >= 2
        and toks[i - 2].kind == "ident"
    ):
        callee, macro = toks[i - 2].text, True
    frame = Frame(tok.text, callee, macro, method, attribute, start=i)
    if tok.text == "{" and pending_item is not None:
        frame.item_kind, frame.item = pending_item
    return frame


@dataclass
class Located:
    """A code token with the brackets that enclose it, outermost first."""

    index: int
    token: Token
    frames: list[Frame] = field(default_factory=list)


def walk(tokens: list[Token]) -> list[Located]:
    """Pairs every code token with its enclosing frames (comments dropped)."""
    toks = code(tokens)
    stack: list[Frame] = []
    out: list[Located] = []
    pending_item: tuple[str, str] | None = None
    for i, tok in enumerate(toks):
        if (
            tok.kind == "ident"
            and tok.text in ("enum", "struct", "fn", "impl", "mod", "trait")
            and i + 1 < len(toks)
        ):
            nxt = toks[i + 1]
            pending_item = (tok.text, nxt.text if nxt.kind == "ident" else "")
        if tok.text == ";" and pending_item is not None and pending_item[0] != "fn":
            pending_item = None
        if tok.kind == "punct" and tok.text in _CLOSE:
            out.append(Located(i, tok, list(stack)))
            frame = _frame_for(toks, i, pending_item)
            if tok.text == "{":
                pending_item = None
            stack.append(frame)
            continue
        if tok.kind == "punct" and tok.text in (")", "]", "}"):
            if stack:
                stack.pop().end = i
            out.append(Located(i, tok, list(stack)))
            continue
        out.append(Located(i, tok, list(stack)))
    return out


_ITEM_KEYWORDS = frozenset(
    {"fn", "impl", "mod", "struct", "enum", "trait", "type", "const", "static", "use",
     "extern", "unsafe", "async", "macro_rules", "let", "union"}
)


def _list_member(toks: list[Token], start: int) -> bool:
    """Whether the attributed code at `start` is a struct field, enum variant or match arm.

    Those end at a `,`; an item or statement does not (`fn f<A, B>()`), so it ends at its
    `;` or body. Further attributes and a visibility are skipped first.
    """
    i = start
    while i < len(toks):
        if toks[i].text == "#" and i + 1 < len(toks) and toks[i + 1].text == "[":
            depth, i = 0, i + 1
            while i < len(toks):
                depth += {"[": 1, "]": -1}.get(toks[i].text, 0)
                i += 1
                if depth == 0:
                    break
        elif toks[i].text == "pub":
            i += 1
            if i < len(toks) and toks[i].text == "(":
                while i < len(toks) and toks[i].text != ")":
                    i += 1
                i += 1
        else:
            return toks[i].text not in _ITEM_KEYWORDS
    return False


def cfg_test_ranges(tokens: list[Token]) -> list[tuple[int, int]]:
    """Line ranges of items under `#[cfg(test)]` (or `#[test]`), inclusive.

    A range ends with its item, or with the field, variant or arm the attribute is on.
    `#[cfg(not(test))]` and `#[cfg_attr(…)]` do not count.
    """
    toks = code(tokens)
    ranges: list[tuple[int, int]] = []
    i = 0
    while i < len(toks):
        if toks[i].text == "#" and i + 2 < len(toks) and toks[i + 1].text == "[":
            j, depth = i + 1, 0
            while j < len(toks):
                if toks[j].text == "[":
                    depth += 1
                elif toks[j].text == "]":
                    depth -= 1
                    if depth == 0:
                        break
                j += 1
            inner = [t.text for t in toks[i + 2 : j]]
            is_test = inner == ["test"] or (
                inner[:1] == ["cfg"] and "test" in inner and "not" not in inner
            )
            if is_test:
                start_line = toks[i].line
                k, depth = j + 1, 0
                ends = (";", ",") if _list_member(toks, j + 1) else (";",)
                while k < len(toks):
                    t = toks[k].text
                    if t in "([{":
                        depth += 1
                    elif t in ")]}":
                        depth -= 1
                        if depth < 0:
                            k -= 1  # the enclosing body closed: the member ended before
                            break
                        if depth == 0 and t == "}":
                            break
                    elif t in ends and depth == 0:
                        break
                    k += 1
                end_line = toks[min(k, len(toks) - 1)].end_line
                ranges.append((start_line, end_line))
                i = k + 1
                continue
            i = j + 1
            continue
        i += 1
    return ranges


def in_ranges(line: int, ranges: list[tuple[int, int]]) -> bool:
    """Whether `line` falls in one of the inclusive `ranges`."""
    return any(a <= line <= b for a, b in ranges)


def lex_file(path: Path) -> list[Token]:
    """Tokenizes a file read as UTF-8 (undecodable bytes replaced)."""
    return tokenize(path.read_text(encoding="utf-8", errors="replace"))
