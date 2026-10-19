"""Text predicates shared by the note lint and the translation validator."""

import re
import unicodedata
from collections import Counter

MARKUP_HINT_RE = re.compile(r"<[A-Za-z]|</|&[A-Za-z#][A-Za-z0-9]*;")
_UNSAFE_RES = (
    ("url", re.compile(r"[A-Za-z][A-Za-z0-9+.-]*://\S+")),
    ("scheme separator", re.compile(r"://")),
    ("e-mail", re.compile(r"[^\s@<>()\[\]{}]+@[^\s@<>()\[\]{}]+\.[A-Za-z]{2,}")),
    # Two or more labels, a 2+ letter TLD, and at least one label of 2+ chars
    # before it, so abbreviations such as "z.B." or "p.ej." do not match.
    ("domain", re.compile(r"(?<![\w.])(?:[A-Za-z0-9-]+\.)*[A-Za-z0-9-]{2,}\.[A-Za-z]{2,63}(?![\w.]*\w)")),
    ("dollar", re.compile(r"\$")),
    ("backtick", re.compile(r"`")),
    ("command", re.compile(r"(?<!\w)(?:sudo|curl|wget|sh -c)(?!\w)")),
    ("path", re.compile(r"(?:^|(?<=[\s(\"'«“]))(?:~/|/)[^\s/]")),
)
BIDI_CONTROLS = frozenset("‪‫‬‭‮⁦⁧⁨⁩")
_KEPT_CONTROLS = ("\n", "\t")
# First word(s) of the Unicode character names each non-Latin language uses.
SCRIPTS = {
    "ar": ("ARABIC",),
    "bg": ("CYRILLIC",),
    "el": ("GREEK",),
    "he": ("HEBREW",),
    "hi": ("DEVANAGARI",),
    "ja": ("HIRAGANA", "KATAKANA", "HALFWIDTH KATAKANA", "CJK"),
    "ka": ("GEORGIAN",),
    "ko": ("HANGUL", "HALFWIDTH HANGUL", "CJK"),
    "mr": ("DEVANAGARI",),
    "ne": ("DEVANAGARI",),
    "ru": ("CYRILLIC",),
    "sr": ("CYRILLIC",),
    "ta": ("TAMIL",),
    "uk": ("CYRILLIC",),
    "zh_CN": ("CJK",),
    "zh_TW": ("CJK",),
}
_ZWJ, _ZWNJ = "‍", "‌"
_PLACEHOLDER_RE = re.compile(r"\{[A-Za-z_][A-Za-z0-9_]*\}")


def mnemonic_count(text: str) -> int:
    """GTK mnemonics in `text`: `_X` counts, `__` is a literal underscore.

    `{name}` placeholders are skipped: `{pane_number}` is filled before GTK
    sees the label, so its underscore is never a mnemonic.
    """
    text = _PLACEHOLDER_RE.sub("", text)
    count, i = 0, 0
    while i < len(text):
        if text[i] == "_":
            if text.startswith("__", i):
                i += 2
                continue
            if i + 1 < len(text):
                count += 1
        i += 1
    return count


def markup_hints(text: str) -> Counter:
    """Tag openings, closings and entities that make Pango parse `text` as markup."""
    return Counter(MARKUP_HINT_RE.findall(text))


def unsafe_tokens(text: str) -> Counter:
    """URLs, domains, e-mails and command-shaped tokens, keyed by kind and text."""
    found: Counter = Counter()
    for kind, pattern in _UNSAFE_RES:
        for match in pattern.finditer(text):
            found[f"{kind} {match.group()!r}"] += 1
    return found


def control_problems(form: str, source: str) -> list[str]:
    """Control and bidi characters in `form` that `source` does not justify."""
    problems = []
    for char in _KEPT_CONTROLS:
        if form.count(char) != source.count(char):
            problems.append(f"{char!r} count {form.count(char)} differs from the source's {source.count(char)}")
    for char in sorted(set(form)):
        code = ord(char)
        if char not in _KEPT_CONTROLS and (code < 0x20 or 0x7F <= code <= 0x9F):
            problems.append(f"control character U+{code:04X}")
        elif char in BIDI_CONTROLS and form.count(char) > source.count(char):
            problems.append(f"bidi control U+{code:04X}")
    return problems


def grapheme_len(text: str) -> int:
    """User-perceived characters: combining marks, joiners, variation selectors and
    the character after a ZWJ extend the previous cluster (approximates UAX #29)."""
    count, joined = 0, False
    for char in text:
        category = unicodedata.category(char)
        extends = (
            category in ("Mn", "Me", "Mc")
            or char in (_ZWJ, _ZWNJ)
            or 0xFE00 <= ord(char) <= 0xFE0F
            or 0x1F3FB <= ord(char) <= 0x1F3FF
            or joined
        )
        if not extends:
            count += 1
        joined = char == _ZWJ
    return count


def has_word(text: str, word: str) -> bool:
    """Case-sensitive whole-word match with Unicode word boundaries."""
    return re.search(rf"(?<!\w){re.escape(word)}(?!\w)", text) is not None


# Scripts written without spaces between words (CJK, Thai) or with articles
# and clitics attached to the word (Arabic اللوحة/باللوحة, Hebrew בלשונית):
# a glossary target is found anywhere inside a word there.
_UNSPACED = ("CJK", "HIRAGANA", "KATAKANA", "HALFWIDTH", "HANGUL", "THAI", "ARABIC", "HEBREW")
_SPACELESS = _UNSPACED[:6]
_VOWELS = frozenset("aeiouyàâäéèêëîïôöùûüœæáíóúãõåø" "аеёиоуыэюяьй" "αεηιουωάέήίόύώ")
_SUFFIX = r"\w{0,4}"  # inflected endings: onglet→onglets, panneau→panneaux, вкладка→вкладку
_TATWEEL = "ـ"
# British spellings in source terms and msgids, folded to American ones so a
# "colour scheme" glossary key also covers a "Color Scheme" msgid.
_BRITISH = {"colour": "color", "colours": "colors", "behaviour": "behavior", "centre": "center",
            "grey": "gray", "favourite": "favorite", "licence": "license"}


def _fold(text: str) -> str:
    """Casefolded, without combining marks (Arabic/Hebrew vowel points) or tatweel;
    the curly apostrophe counts as a straight one."""
    text = unicodedata.normalize("NFD", text.casefold()).replace("’", "'").replace(_TATWEEL, "")
    return unicodedata.normalize("NFC", "".join(c for c in text if unicodedata.category(c) != "Mn"))


def _unspaced(text: str) -> bool:
    """Whether `text` has a letter from a script `_UNSPACED` covers."""
    return any(unicodedata.name(c, "").startswith(_UNSPACED) for c in text)


def _stem(word: str) -> str:
    """A target word as a regex allowing a short inflected ending: trailing
    vowels drop for words long enough to keep a 3-letter stem."""
    stem = word.rstrip("".join(_VOWELS)) if len(word) >= 4 else word
    if len(stem) < 3:
        stem = word
    return re.escape(stem) + _SUFFIX


def has_term(text: str, term: str) -> bool:
    """Whether the glossary target `term` occurs in the translation `text`, inflected or not.

    Case- and diacritic-insensitive. In unspaced scripts every word of the term
    must occur inside the text (a final ة also matches ت and ات); elsewhere the
    words must start words of the text, in order, each allowing a short ending.
    """
    text, words = _fold(text), _fold(term).split()
    if not words:
        return False
    if _unspaced(term):
        return all(re.search(re.escape(w[:-1]) + "(?:ة|ت|ات)" if w.endswith("ة") else re.escape(w), text)
                   for w in words)
    parts = [_stem(part) for word in words for part in re.split(r"\W+", word) if part]
    return re.search(r"(?<!\w)" + r"\W+".join(parts) + r"(?!\w)", text) is not None


def _american(text: str) -> str:
    """Casefolded `text` with British spellings replaced by American ones."""
    return re.sub(r"\w+", lambda m: _BRITISH.get(m.group(), m.group()), text.casefold())


def source_has_term(source: str, term: str) -> bool:
    """Whether the English glossary `term` occurs in `source` as whole words,
    ignoring case and British/American spelling; its last word may take -s/-es."""
    words = _american(term).split()
    if not words:
        return False
    pattern = r"\s+".join(map(re.escape, words)) + "(?:e?s)?"
    return re.search(rf"(?<!\w){pattern}(?!\w)", _american(source)) is not None


_LATIN_WORD_RE = re.compile(r"[A-Za-zÀ-ÖØ-öø-ɏ]{2,}")


def foreign_words(code: str, form: str, allowed: set[str]) -> list[str]:
    """Latin-script words (two letters or more) in a translation into a
    non-Latin-script language that are not in `allowed` (casefolded) or that are
    glued to a letter of a spaced script ("offersها": an English word given an
    Arabic suffix; Japanese and Korean attach particles to names, so CJK and
    Hangul neighbours do not count); empty for Latin-script languages. Single
    letters are mnemonics or labels."""
    if code not in SCRIPTS:
        return []

    def glued(match) -> bool:
        """A letter of a spaced script (necessarily non-Latin) touches the word."""
        near = [form[i] for i in (match.start() - 1, match.end()) if 0 <= i < len(form)]
        return any(unicodedata.category(c).startswith("L") and not unicodedata.name(c, "").startswith(_SPACELESS)
                   for c in near)
    return [m.group() for m in _LATIN_WORD_RE.finditer(form) if glued(m) or m.group().casefold() not in allowed]


def latin_words(text: str) -> set[str]:
    """The casefolded Latin-script words of `text`."""
    return {w.casefold() for w in _LATIN_WORD_RE.findall(text)}


def remove_words(text: str, words: list[str] | tuple[str, ...]) -> str:
    """`text` with every whole-word occurrence of `words` blanked out."""
    for word in words:
        text = re.sub(rf"(?<!\w){re.escape(word)}(?!\w)", " ", text)
    return text


def script_share(code: str, text: str) -> float | None:
    """Share of letters in `text` written in `code`'s script; None if `code` is
    Latin-script or `text` has no letters."""
    prefixes = SCRIPTS.get(code)
    if prefixes is None:
        return None
    letters = [c for c in text if unicodedata.category(c).startswith("L")]
    if not letters:
        return None
    native = sum(1 for c in letters if unicodedata.name(c, "").startswith(prefixes))
    return native / len(letters)
