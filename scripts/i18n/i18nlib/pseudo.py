"""Pseudo-locale transform: every letter visibly altered, every structure kept.

`pseudo` accents ASCII letters, wraps the text in ⟦…⟧ and pads it by 30 %
so that untranslated or truncated text shows up in the running app. What
gettext, GTK or the filler parse stays byte-identical: `{name}`
placeholders, `{{`/`}}` escapes, Pango tags and entities, `_` mnemonics
together with their letter, and `\\n`. Leading and trailing newlines stay
outside the brackets, because `msgfmt -c` requires msgid and msgstr to agree
on them.
"""

from __future__ import annotations

import re

import polib

OPEN, CLOSE, PAD = "⟦", "⟧", "·"
STYLES = ("accents", "brackets")
LOCALE = "en@pseudo"

_ACCENTS = str.maketrans(
    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ",
    "åƀçđéƒĝĥîĵķļɱñöþǫŕšţûṽŵẋýžÅƁÇĐÉƑĜĤÎĴĶĻṀÑÖÞǪŔŠŢÛṼŴẊÝŽ",
)
# Structure the transform must not touch, matched left to right. A mnemonic is
# `_` followed by a letter or digit, so `_{n}` keeps `{n}` a placeholder.
_TOKEN = re.compile(
    r"\{\{|\}\}|\{[A-Za-z_][A-Za-z0-9_]*\}|<[^<>]*>|&(?:[A-Za-z]+|#[0-9]+|#x[0-9A-Fa-f]+);|_[^\W_]"
)


def tokens(text: str) -> list[str]:
    """The structural tokens of `text`, in order; equal before and after `pseudo`."""
    return _TOKEN.findall(text)


def pseudo(text: str, style: str = "accents") -> str:
    """`text` altered for the pseudo-locale; see the module docstring for what is kept."""
    if style not in STYLES:
        raise ValueError(f"unknown pseudo style {style!r}")
    inner = text.strip("\n")
    if not inner:
        return text
    lead = text[: len(text) - len(text.lstrip("\n"))]
    trail = text[len(text.rstrip("\n")) :]
    pieces: list[str] = []
    visible = 0
    position = 0
    for match in _TOKEN.finditer(inner):
        plain = inner[position : match.start()]
        pieces.append(plain.translate(_ACCENTS) if style == "accents" else plain)
        visible += len(plain)
        token = match.group(0)
        pieces.append(token)
        if token.startswith("_"):
            visible += 1
        position = match.end()
    tail = inner[position:]
    pieces.append(tail.translate(_ACCENTS) if style == "accents" else tail)
    visible += len(tail)
    padding = PAD * ((3 * visible + 9) // 10)
    return f"{lead}{OPEN}{''.join(pieces)}{padding}{CLOSE}{trail}"


def pseudo_catalogue(pot: polib.POFile, style: str = "accents") -> polib.POFile:
    """An en@pseudo po built from the pot, with every live entry passed through `pseudo`.

    Skips obsolete entries and translator-credits. Keeps msgctxt, references
    and format flags; never sets fuzzy. Plural entries get English's rule and
    two forms, from msgid and msgid_plural.
    """
    po = polib.POFile()
    po.metadata = {
        "Project-Id-Version": "tililix",
        "PO-Revision-Date": "2026-10-19 00:00+0000",
        "Last-Translator": "pseudo.py",
        "Language-Team": "none",
        "Language": LOCALE,
        "MIME-Version": "1.0",
        "Content-Type": "text/plain; charset=UTF-8",
        "Content-Transfer-Encoding": "8bit",
        "Plural-Forms": "nplurals=2; plural=(n != 1);",
    }
    for entry in pot:
        if entry.obsolete or entry.msgid in ("", "translator-credits"):
            continue
        new = polib.POEntry(
            msgctxt=entry.msgctxt,
            msgid=entry.msgid,
            occurrences=list(entry.occurrences),
            flags=[flag for flag in entry.flags if flag != "fuzzy"],
        )
        if entry.msgid_plural:
            new.msgid_plural = entry.msgid_plural
            new.msgstr_plural = {0: pseudo(entry.msgid, style), 1: pseudo(entry.msgid_plural, style)}
        else:
            new.msgstr = pseudo(entry.msgid, style)
        po.append(new)
    return po
