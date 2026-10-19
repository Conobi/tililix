"""`check.py markup`: libadwaita widgets that would parse translated text as markup.

Two families, confirmed against libadwaita 1.6's GIR/UI files:

* `use-markup` defaults to TRUE (AdwPreferencesRow since 1.2, AdwBanner since
  1.3, AdwToast since 1.4): every builder chain or `::new` binding must turn it
  off with `.use_markup(false)` / `.set_use_markup(false)`.
* No property at all, the label is always markup (AdwPreferencesGroup title and
  description, AdwPreferencesPage description, AdwStatusPage description,
  AdwAboutDialog comments, AdwTabPage indicator tooltip): the argument must go
  through `glib::markup_escape_text`.

A `// i18n-markup: <reason>` comment on the line (or the one above) accepts a
site whose msgid is flagged `markup`; the `notes` check enforces the flag.
"""

from __future__ import annotations

from pathlib import Path

from .rustlex import cfg_test_ranges, code, in_ranges, lex_file, walk
from .sources import Finding, annotation, comment_lines, rust_files

USE_MARKUP_TYPES = frozenset(
    {
        "PreferencesRow",
        "ActionRow",
        "ComboRow",
        "EntryRow",
        "ExpanderRow",
        "PasswordEntryRow",
        "SpinRow",
        "SwitchRow",
        "ButtonRow",
        "Banner",
        "Toast",
    }
)
ALWAYS_MARKUP = {
    "PreferencesGroup": frozenset(
        {"title", "description", "set_title", "set_description"}
    ),
    "PreferencesPage": frozenset({"description", "set_description"}),
    "StatusPage": frozenset({"description", "set_description"}),
    "AboutDialog": frozenset({"comments", "set_comments"}),
}
# Always-markup setters, flagged on any receiver: AdwTabPage comes from
# AdwTabView::append, and groups are often passed around rather than built in
# place. Every `set_description` in Tililix's GTK stack is a markup one.
MARKUP_SETTERS = frozenset({"set_indicator_tooltip", "set_description"})
ESCAPERS = frozenset({"markup_escape_text"})
_CONSTRUCTORS = frozenset({"new", "builder", "with_title", "with_label"})


def _close(located, start: int) -> int:
    """Index of the token closing the bracket opened at `start`."""
    end = located[start].frames  # frames *before* the bracket
    depth = len(end)
    for j in range(start + 1, len(located)):
        if len(located[j].frames) == depth and located[j].token.text in ")]}":
            return j
    return len(located) - 1


def _chain_end(located, start: int) -> int:
    """Index of the token that ends the expression statement starting at `start`."""
    depth = len(located[start].frames)
    for j in range(start, len(located)):
        if len(located[j].frames) < depth:
            return j
        if len(located[j].frames) == depth and located[j].token.text in (";", ","):
            return j
    return len(located) - 1


def _has_call(toks, a: int, b: int, method: str, arg: str) -> bool:
    """Whether `.method(arg)` occurs between token indices a and b."""
    for j in range(a, b):
        if (
            toks[j].text == "."
            and j + 3 < len(toks)
            and toks[j + 1].text == method
            and toks[j + 2].text == "("
            and toks[j + 3].text == arg
        ):
            return True
    return False


def _escaped_args(located, toks, a: int, b: int, methods: frozenset[str]) -> list[int]:
    """Token indices of `.method(` calls in [a, b) whose argument lacks an escaper."""
    bad = []
    for j in range(a, b):
        if (
            toks[j].text == "."
            and j + 2 < b
            and toks[j + 1].text in methods
            and toks[j + 2].text == "("
        ):
            close = _close(located, j + 2)
            if not any(toks[k].text in ESCAPERS for k in range(j + 3, close)):
                bad.append(j + 1)
    return bad


def check_file(path: Path, rel: str) -> list[Finding]:
    """Findings for one file."""
    tokens = lex_file(path)
    comments = comment_lines(tokens)
    tests = cfg_test_ranges(tokens)
    located = walk(tokens)
    toks = code(tokens)
    out: list[Finding] = []

    def accepted(line: int) -> bool:
        reason = annotation(comments, line, "i18n-markup")
        if reason == "":
            out.append(Finding(rel, line, "markup", "i18n-markup needs a reason"))
            return True
        return reason is not None

    for j in _escaped_args(located, toks, 0, len(toks), MARKUP_SETTERS):
        if not in_ranges(toks[j].line, tests) and not accepted(toks[j].line):
            out.append(
                Finding(
                    rel,
                    toks[j].line,
                    "markup",
                    f"{toks[j].text} is always markup; pass glib::markup_escape_text(…)",
                )
            )
    for i in range(len(toks) - 3):
        ty, sep, ctor = toks[i], toks[i + 1], toks[i + 2]
        if (
            sep.text != "::"
            or ctor.text not in _CONSTRUCTORS
            or in_ranges(ty.line, tests)
        ):
            continue
        if (
            i >= 2
            and toks[i - 1].text == "::"
            and toks[i - 2].text in ("gtk4", "gtk", "glib")
        ):
            continue  # gtk4::Label etc. are not libadwaita types
        if ty.text in USE_MARKUP_TYPES:
            end = _chain_end(located, i)
            if _has_call(toks, i, end, "use_markup", "false"):
                continue
            # `let x = Type::new(…);` then `x.set_use_markup(false)` in the same block.
            head = i
            while head >= 2 and toks[head - 1].text == "::":
                head -= 2
            if (
                head >= 2
                and toks[head - 1].text == "="
                and toks[head - 2].kind == "ident"
            ):
                name = toks[head - 2].text
                block = next(
                    (f for f in reversed(located[i].frames) if f.open == "{"), None
                )
                block_end = (
                    block.end if block is not None and block.end > 0 else len(toks) - 1
                )
                if any(
                    toks[j].text == name
                    and toks[j + 1].text == "."
                    and toks[j + 2].text == "set_use_markup"
                    and toks[j + 4].text == "false"
                    for j in range(end, min(block_end, len(toks) - 5))
                ):
                    continue
            if not accepted(ty.line):
                out.append(
                    Finding(
                        rel,
                        ty.line,
                        "markup",
                        f"{ty.text} parses markup by default; add .use_markup(false)",
                    )
                )
        elif ty.text in ALWAYS_MARKUP:
            methods = ALWAYS_MARKUP[ty.text]
            end = _chain_end(located, i)
            for j in _escaped_args(located, toks, i, end, methods):
                if not accepted(toks[j].line):
                    out.append(
                        Finding(
                            rel,
                            toks[j].line,
                            "markup",
                            f"{ty.text}.{toks[j].text} is always markup; pass glib::markup_escape_text(…)",
                        )
                    )
            head = i
            while head >= 2 and toks[head - 1].text == "::":
                head -= 2
            if (
                head >= 2
                and toks[head - 1].text == "="
                and toks[head - 2].kind == "ident"
            ):
                name = toks[head - 2].text
                block = next(
                    (f for f in reversed(located[i].frames) if f.open == "{"), None
                )
                block_end = (
                    block.end if block is not None and block.end > 0 else len(toks) - 1
                )
                for j in range(end, min(block_end, len(toks) - 2)):
                    if toks[j].text == name and toks[j + 1].text == ".":
                        for k in _escaped_args(
                            located,
                            toks,
                            j + 1,
                            min(j + 4, len(toks)),
                            methods - MARKUP_SETTERS,
                        ):
                            if not accepted(toks[k].line):
                                out.append(
                                    Finding(
                                        rel,
                                        toks[k].line,
                                        "markup",
                                        f"{ty.text}.{toks[k].text} is always markup; pass glib::markup_escape_text(…)",
                                    )
                                )
    return out


def run(root: Path, only: list[Path] | None = None) -> list[Finding]:
    """Runs the check over tililix-gtk (the only crate that builds widgets)."""
    findings: list[Finding] = []
    for path in rust_files(root, ("tililix-gtk",), only):
        findings.extend(check_file(path, path.relative_to(root).as_posix()))
    return sorted(set(findings))
