"""`check.py errors`: GUI-reaching errors reach widgets only via `message(Lang::Ui)`.

A binding is typed as a GUI-reaching error (listed in `gui-errors.toml`) when:
* it is declared `name: [&][path::]Type` (parameter or `let`);
* it is the `Err(name)` pattern of a `match`/`if let`/`let … else` whose
  scrutinee calls a function returning the type (indexed across the crates);
* it is the closure parameter `|name|` of `map_err`/`unwrap_or_else`/
  `or_else`/`inspect_err`/`map_or_else` (or `map` after `.err()`) on such a
  call, or on a local bound by an untyped `let r = call(…);` that keeps the
  `Result`;
* it is bound by `Self::Variant(name)`/`Self::Variant { name, .. }` inside a
  `fn message` where that field's type is GUI-reaching (the nesting rule);
* a `// i18n-error: Type` comment sits on the line above the binding.

Within the binding's function, rendering it with its Display is rejected:
`name.to_string()`, `{name}`/`{name:?}` in a format macro or a `_f` template,
or `name` as a format/`_f` argument; `ToString::to_string` passed to one of
those closure methods renders the error the same way. Log macros are allowed
(logs stay English).
"""

from __future__ import annotations

import re
from dataclasses import dataclass
from pathlib import Path

from .rustlex import Located, code, lex_file, walk
from .sources import (
    FORMAT_KEYWORDS,
    FORMAT_MACROS,
    LOG_MACROS,
    Finding,
    GuiError,
    annotation,
    comment_lines,
    gui_names_for,
    load_gui_errors,
    rust_files,
)

ALL_CRATES = ("tililix-core", "tililix-render", "tililix-pty", "tililix-gtk")
CLOSURE_METHODS = frozenset(
    {"map_err", "unwrap_or_else", "or_else", "inspect_err", "map_or_else", "map"}
)
# Methods whose closure gets the Ok value, unless `.err()` came first.
OK_CLOSURE_METHODS = frozenset({"map"})
# A `let` initialiser holding one of these no longer holds the call's `Result`.
_RESULT_CONSUMERS = frozenset(
    {
        "?",
        "unwrap",
        "expect",
        "unwrap_or",
        "unwrap_or_else",
        "unwrap_or_default",
        "ok",
        "err",
        "map_err",
        "is_ok",
        "is_err",
    }
)
_INLINE = re.compile(r"\{([A-Za-z_][A-Za-z0-9_]*)(?::[^{}]*)?\}")


@dataclass(frozen=True)
class Binding:
    """A local name known to hold a GUI-reaching error, and where it is live."""

    name: str
    type: str
    start: int  # token index from which the binding is live
    end: int  # token index where its function ends


def index_functions(root: Path, gui_types: dict[str, GuiError]) -> dict[str, str]:
    """Function name → GUI-reaching error type found in its return type."""
    index: dict[str, str] = {}
    for path in rust_files(root, ALL_CRATES, None):
        gui = gui_names_for(path.relative_to(root).as_posix(), gui_types)
        toks = code(lex_file(path))
        for i in range(len(toks) - 1):
            if toks[i].text != "fn" or toks[i + 1].kind != "ident":
                continue
            j, seen_arrow = i + 2, False
            while j < len(toks) and toks[j].text not in ("{", ";", "where"):
                if toks[j].text == "->":
                    seen_arrow = True
                elif seen_arrow and toks[j].text in gui:
                    index[toks[i + 1].text] = toks[j].text
                    break
                j += 1
    return index


def variant_fields(
    root: Path, gui_types: dict[str, GuiError]
) -> dict[tuple[str, str], dict[str, str]]:
    """(Enum, Variant) → {field position or name: GUI-reaching type} for GUI enums."""
    out: dict[tuple[str, str], dict[str, str]] = {}
    for path in rust_files(root, ALL_CRATES, None):
        gui = gui_names_for(path.relative_to(root).as_posix(), gui_types)
        located = walk(lex_file(path))
        for loc in located:
            frames = loc.frames
            if (
                not frames
                or frames[-1].open != "{"
                or frames[-1].item_kind != "enum"
                or frames[-1].item not in gui
            ):
                continue
            tok = loc.token
            if tok.kind != "ident" or loc.index + 1 >= len(located):
                continue
            nxt = located[loc.index + 1].token.text
            if nxt not in ("(", "{"):
                continue
            fields: dict[str, str] = {}
            depth, pos, name = 0, 0, None
            for later in located[loc.index + 1 :]:
                t = later.token
                if t.text in "({[<":
                    depth += 1
                elif t.text in ")}]>":
                    depth -= 1
                    if depth == 0:
                        break
                elif t.text == "," and depth == 1:
                    pos, name = pos + 1, None
                elif nxt == "{" and depth == 1 and t.kind == "ident" and name is None:
                    name = t.text
                if t.kind == "ident" and t.text in gui and depth >= 1:
                    fields[name if nxt == "{" and name else str(pos)] = t.text
            if fields:
                out[(frames[-1].item, tok.text)] = fields
    return out


def _in_fn(located: list[Located], i: int) -> bool:
    """Whether token i is in a function body or in a function's parameter list."""
    frames = located[i].frames
    if any(f.open == "{" and f.item_kind == "fn" for f in frames):
        return True
    if frames and frames[-1].open == "(":
        start = frames[-1].start
        for k in range(start - 1, max(start - 12, -1), -1):
            text = located[k].token.text
            if text == "fn":
                return True
            if text in ("{", "}", ";"):
                return False
    return False


def _fn_end(located: list[Located], i: int) -> int:
    """End of the function whose body contains token i, or of the next body after i."""
    for frame in reversed(located[i].frames):
        if frame.open == "{" and frame.item_kind == "fn":
            return frame.end if frame.end > 0 else len(located) - 1
    for j in range(i, len(located)):
        # The body's frame is the one this `{` pushes: read it from the next token.
        if (
            located[j].token.text == "{"
            and j + 1 < len(located)
            and located[j + 1].frames
        ):
            f = located[j + 1].frames[-1]
            return f.end if f.end > 0 else len(located) - 1
    return len(located) - 1


def _statement_tokens(located: list[Located], i: int) -> range:
    """Token range of the statement holding token i, at i's bracket depth."""
    depth = len(located[i].frames)
    a = i
    while a > 0:
        prev = located[a - 1]
        if len(prev.frames) < depth or (
            len(prev.frames) == depth and prev.token.text in (";", "{", "}")
        ):
            break
        a -= 1
    return range(a, i)


def _scrutinee(located: list[Located], err_index: int) -> range:
    """Tokens of the expression an `Err(x)` pattern is matched against."""
    toks = [l.token for l in located]
    j = err_index + 4  # after `Err ( x )`
    if j < len(toks) and toks[j].text == "=":  # if let / while let / let-else
        depth = len(located[j].frames)
        k = j + 1
        while k < len(toks) and not (
            len(located[k].frames) == depth and toks[k].text in ("{", ";", "else")
        ):
            k += 1
        return range(j + 1, k)
    for frame in reversed(located[err_index].frames):  # match arm: walk back to `match`
        if frame.open == "{":
            k = frame.start - 1
            while k >= 0 and toks[k].text != "match" and toks[k].text not in (";", "}"):
                k -= 1
            if k >= 0 and toks[k].text == "match":
                return range(k + 1, frame.start)
            break
    return range(0)


def _calls_indexed(toks, rng: range, index: dict[str, str]) -> str | None:
    """The GUI error type returned by the first indexed function called in `rng`."""
    for k in rng:
        if (
            toks[k].kind == "ident"
            and toks[k].text in index
            and k + 1 < len(toks)
            and toks[k + 1].text in ("(", "::")
        ):
            return index[toks[k].text]
    return None


def result_bindings(located: list[Located], index: dict[str, str]) -> list[Binding]:
    """Locals bound by an untyped `let r = call(…);` that keep an indexed call's `Result`."""
    toks = [l.token for l in located]
    out: list[Binding] = []
    n = len(toks)
    for i, t in enumerate(toks):
        if t.text != "let" or t.kind != "ident":
            continue
        k = i + 2 if i + 1 < n and toks[i + 1].text == "mut" else i + 1
        if k + 1 >= n or toks[k].kind != "ident" or toks[k + 1].text != "=":
            continue
        depth = len(located[i].frames)
        j = k + 2
        while j < n and not (len(located[j].frames) == depth and toks[j].text == ";"):
            j += 1
        init = range(k + 2, j)
        if any(toks[m].text in _RESULT_CONSUMERS for m in init):
            continue
        ty = _calls_indexed(toks, init, index)
        if ty:
            out.append(Binding(toks[k].text, ty, j, _fn_end(located, i)))
    return out


def _source_type(
    toks, rng: range, index: dict[str, str], results: list[Binding]
) -> str | None:
    """The GUI error type of the `Result` a method chain in `rng` works on, if known."""
    ty = _calls_indexed(toks, rng, index)
    if ty:
        return ty
    for k in rng:
        if toks[k].kind == "ident" and (k == 0 or toks[k - 1].text not in (".", "::")):
            for r in results:
                if r.name == toks[k].text and r.start <= k <= r.end:
                    return r.type
    return None


def _takes_error(toks, rng: range, method: int) -> bool:
    """Whether the closure of the method at token `method` is given the error."""
    if toks[method].text not in OK_CLOSURE_METHODS:
        return True
    return any(
        toks[k].text == "err" and k + 1 < len(toks) and toks[k + 1].text == "("
        for k in rng
        if k < method
    )


def path_renders(
    located: list[Located], index: dict[str, str], results: list[Binding]
) -> list[tuple[int, str]]:
    """`ToString::to_string` given to a closure method of a GUI error: (token, type)."""
    toks = [l.token for l in located]
    out: list[tuple[int, str]] = []
    for i, t in enumerate(toks):
        if (
            t.text in CLOSURE_METHODS
            and i + 5 < len(toks)
            and toks[i + 1].text == "("
            and toks[i + 2].text == "ToString"
            and toks[i + 3].text == "::"
            and toks[i + 4].text == "to_string"
            and toks[i + 5].text == ")"
        ):
            rng = _statement_tokens(located, i)
            ty = _source_type(toks, rng, index, results)
            if ty and _takes_error(toks, rng, i):
                out.append((i + 2, ty))
    return out


def bindings(
    located: list[Located],
    comments,
    index: dict[str, str],
    gui: set[str],
    fields,
    results: list[Binding] = (),
) -> list[Binding]:
    """Every GUI-error binding in one file (see the module doc)."""
    toks = [l.token for l in located]
    out: list[Binding] = []
    n = len(toks)
    for i, t in enumerate(toks):
        if t.kind != "ident" and t.text != "::":
            continue
        # name: [&] [path::]Type, in a fn signature or body (not a struct/enum field)
        if i + 2 < n and toks[i + 1].text == ":" and _in_fn(located, i):
            k = i + 2
            while k < n and toks[k].text in ("&", "mut", "'"):
                k += 1
            while k + 1 < n and toks[k + 1].text == "::":
                k += 2
            if (
                k < n
                and toks[k].text in gui
                and (k + 1 >= n or toks[k + 1].text != "::")
            ):
                out.append(Binding(t.text, toks[k].text, i, _fn_end(located, i)))
                continue
        # Err(name) on an indexed call
        if (
            t.text == "Err"
            and i + 3 < n
            and toks[i + 1].text == "("
            and toks[i + 2].kind == "ident"
            and toks[i + 3].text == ")"
        ):
            ty = _calls_indexed(toks, _scrutinee(located, i), index)
            if ty:
                out.append(Binding(toks[i + 2].text, ty, i, _fn_end(located, i)))
                continue
        # .map_err(|name| …) on an indexed call or a local holding its Result
        if (
            t.text in CLOSURE_METHODS
            and i + 4 < n
            and toks[i + 1].text == "("
            and toks[i + 2].text == "|"
            and toks[i + 3].kind == "ident"
        ):
            rng = _statement_tokens(located, i)
            ty = _source_type(toks, rng, index, results)
            if ty and _takes_error(toks, rng, i):
                out.append(Binding(toks[i + 3].text, ty, i, _fn_end(located, i)))
                continue
        # Self::Variant(a, b) / Enum::Variant { a, .. } inside fn message
        if (
            t.text == "::"
            and i + 2 < n
            and toks[i + 1].kind == "ident"
            and toks[i + 2].text in ("(", "{")
            and i >= 1
        ):
            fn = next(
                (
                    f.item
                    for f in reversed(located[i].frames)
                    if f.open == "{" and f.item_kind == "fn"
                ),
                None,
            )
            impl = next(
                (
                    f.item
                    for f in reversed(located[i].frames)
                    if f.open == "{" and f.item_kind == "impl"
                ),
                None,
            )
            enum = impl if toks[i - 1].text == "Self" else toks[i - 1].text
            if fn == "message" and (enum, toks[i + 1].text) in fields:
                fmap = fields[(enum, toks[i + 1].text)]
                depth = len(located[i + 2].frames) + 1
                pos, k = 0, i + 3
                while k < n and len(located[k].frames) >= depth:
                    tk = toks[k]
                    if len(located[k].frames) == depth:
                        if tk.text == ",":
                            pos += 1
                        elif tk.kind == "ident" and tk.text not in ("ref", "mut"):
                            key = tk.text if toks[i + 2].text == "{" else str(pos)
                            if key in fmap:
                                bound = tk.text
                                if (
                                    toks[i + 2].text == "{"
                                    and k + 2 < n
                                    and toks[k + 1].text == ":"
                                ):
                                    bound = toks[k + 2].text
                                out.append(
                                    Binding(bound, fmap[key], k, _fn_end(located, k))
                                )
                    k += 1
    # // i18n-error: Type annotations bind the first pattern of the next line,
    # preferring Err(x), then Some(x), then |x|, then `let x`.
    for line, texts in comments.items():
        for text in texts:
            m = re.search(r"i18n-error:\s*([A-Za-z_][A-Za-z0-9_]*)", text)
            if not m or m.group(1) not in gui:
                continue
            on_line = [i for i, t in enumerate(toks) if t.line == line + 1]
            found = None
            for i in on_line:
                if (
                    toks[i].text in ("Err", "Some")
                    and i + 3 < n
                    and toks[i + 1].text == "("
                    and toks[i + 3].text == ")"
                ):
                    found = found or (
                        0 if toks[i].text == "Err" else 1,
                        toks[i + 2].text,
                        i,
                    )
            for i in on_line:
                if (
                    found is None
                    and toks[i].text == "|"
                    and i + 2 < n
                    and toks[i + 1].kind == "ident"
                    and toks[i + 2].text == "|"
                ):
                    found = (2, toks[i + 1].text, i)
                if found is None and toks[i].text == "let" and i + 1 < n:
                    k = i + 2 if toks[i + 1].text == "mut" else i + 1
                    found = (3, toks[k].text, i)
            if found is not None:
                _, name, i = found
                out.append(Binding(name, m.group(1), i, _fn_end(located, i)))
    return out


def violations(located: list[Located], b: Binding) -> list[int]:
    """Token indices where binding `b` is rendered through its Display."""
    toks = [l.token for l in located]
    bad: list[int] = []
    for i in range(b.start + 1, min(b.end + 1, len(toks))):
        t = toks[i]
        frames = located[i].frames
        in_log = any(f.macro and f.callee in LOG_MACROS for f in frames)
        if in_log:
            continue
        fmt = any(
            (f.macro and f.callee in FORMAT_MACROS)
            or (not f.macro and f.callee in FORMAT_KEYWORDS)
            for f in frames
        )
        if t.text == b.name and t.kind == "ident":
            nxt = toks[i + 1].text if i + 1 < len(toks) else ""
            after = toks[i + 2].text if i + 2 < len(toks) else ""
            if (
                nxt == "."
                and after == "to_string"
                or fmt
                and nxt != "."
                and toks[i - 1].text not in (".", "::")
            ):
                bad.append(i)
        elif (
            t.kind == "str"
            and fmt
            and any(m.group(1) == b.name for m in _INLINE.finditer(t.value))
        ):
            bad.append(i)
    return bad


def check_file(
    path: Path,
    rel: str,
    gui: set[str],
    index: dict[str, str],
    fields,
    *,
    messages_only: bool,
) -> list[Finding]:
    """Findings for one file; `messages_only` limits the check to `fn message` bodies."""
    tokens = lex_file(path)
    comments = comment_lines(tokens)
    located = walk(tokens)
    out: list[Finding] = []
    results = result_bindings(located, index)
    hits = [
        (i, b.name, b.type, f"{b.name}.")
        for b in bindings(located, comments, index, gui, fields, results)
        for i in violations(located, b)
    ]
    hits += [
        (i, "ToString::to_string", ty, "a closure calling e.")
        for i, ty in path_renders(located, index, results)
    ]
    for i, name, ty, use in hits:
        loc = located[i]
        fn = next(
            (f.item for f in reversed(loc.frames) if f.open == "{" and f.item_kind == "fn"),
            None,
        )
        if messages_only and fn != "message":
            continue
        if annotation(comments, loc.token.line, "i18n-ignore"):
            continue
        how = "message(lang)" if fn == "message" else "message(Lang::Ui)"
        out.append(
            Finding(
                rel,
                loc.token.line,
                "errors",
                f"`{name}` ({ty}) rendered with its English Display; use {use}{how}",
            )
        )
    return out


def run(root: Path, only: list[Path] | None = None) -> list[Finding]:
    """tililix-gtk: every function; the other crates: `message` impls only."""
    gui_types = load_gui_errors(root / "scripts/i18n/gui-errors.toml")
    if not gui_types:
        return []
    index = index_functions(root, gui_types)
    fields = variant_fields(root, gui_types)
    findings: list[Finding] = []
    for path in rust_files(root, ALL_CRATES, only):
        rel = path.relative_to(root).as_posix()
        gui = gui_names_for(rel, gui_types)
        findings.extend(
            check_file(
                path,
                rel,
                gui,
                index,
                fields,
                messages_only=not rel.startswith("crates/tililix-gtk/"),
            )
        )
    return sorted(set(findings))
