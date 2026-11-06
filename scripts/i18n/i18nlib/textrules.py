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
# Embeddings, overrides and isolates: no more than the source has.
BIDI_CONTROLS = frozenset("‪‫‬‭‮⁦⁧⁨⁩")
# LRM, RLM and ALM: right-to-left languages need a few to order a Latin run or number.
DIRECTION_MARKS = frozenset("\u200e\u200f\u061c")
MAX_DIRECTION_MARKS = 4
# Invisible categories a translation may hold only when its source does:
# format characters (ZWSP, word joiner, BOM, soft hyphen, tags…), line and
# paragraph separators, private use and lone surrogates.
_INVISIBLE_REASONS = {
    "Cf": "invisible character {}: remove it; the source has none and the text needs none",
    "Zl": "line separator {}: remove it; break lines only with the newlines the source has",
    "Zp": "paragraph separator {}: remove it; break lines only with the newlines the source has",
    "Co": "private-use character {}: remove it; fonts show it as a box or nothing",
    "Cs": "lone surrogate {}: remove it; it is half of an encoded character and cannot be saved",
}
_KEPT_CONTROLS = ("\n", "\t")
# First word(s) of the Unicode character names each non-Latin language uses.
SCRIPTS = {
    "ar": ("ARABIC",),
    "bg": ("CYRILLIC",),
    "el": ("GREEK",),
    "he": ("HEBREW",),
    "hi": ("DEVANAGARI",),
    "ja": ("HIRAGANA", "KATAKANA", "HALFWIDTH KATAKANA", "CJK", "IDEOGRAPHIC"),
    "ka": ("GEORGIAN",),
    "ko": ("HANGUL", "HALFWIDTH HANGUL", "CJK", "IDEOGRAPHIC"),
    "mr": ("DEVANAGARI",),
    "ne": ("DEVANAGARI",),
    "ru": ("CYRILLIC",),
    "sr": ("CYRILLIC",),
    "ta": ("TAMIL",),
    "uk": ("CYRILLIC",),
    "zh_CN": ("CJK", "IDEOGRAPHIC"),
    "zh_TW": ("CJK", "IDEOGRAPHIC"),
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


def _named(char: str) -> str:
    """`U+XXXX NAME` (the name when Unicode has one), never the character itself."""
    name = unicodedata.name(char, "")
    return f"U+{ord(char):04X}" + (f" {name}" if name else "")


def control_problems(form: str, source: str, rtl: bool = False) -> list[str]:
    """Control, bidi and invisible characters in `form` that `source` does not justify.

    ZWJ and ZWNJ pass in every language (Persian and Indic scripts need
    them); LRM, RLM and ALM pass only when `rtl`, at most
    MAX_DIRECTION_MARKS per form; bidi embeddings, overrides and isolates
    pass up to the source's count; any other format, separator, private-use
    or surrogate character only when `source` holds it. Translations are
    trusted once validated, so this is the only gate. Each reason says what
    to fix and names characters by code point: it is quoted back to the model.
    """
    problems = []
    for char in _KEPT_CONTROLS:
        if form.count(char) != source.count(char):
            problems.append(f"{char!r} count {form.count(char)} differs from the source's {source.count(char)}")
    for char in sorted(set(form)):
        code, category = ord(char), unicodedata.category(char)
        if char in _KEPT_CONTROLS or char in (_ZWJ, _ZWNJ) or (rtl and char in DIRECTION_MARKS):
            continue
        if code < 0x20 or 0x7F <= code <= 0x9F:
            problems.append(f"control character U+{code:04X}: remove it and write every character as itself, "
                            "never as an escape sequence (a plain space where a no-break space was meant)")
        elif char in BIDI_CONTROLS:
            if form.count(char) > source.count(char):
                hint = "; a U+200F RIGHT-TO-LEFT MARK is enough to keep a Latin run or number in place" if rtl else ""
                problems.append(f"bidi control {_named(char)}: remove it, the source has "
                                f"{source.count(char)}{hint}")
        elif char in DIRECTION_MARKS and char not in source:
            problems.append(f"direction mark {_named(char)}: remove it; only right-to-left languages need one")
        elif category in _INVISIBLE_REASONS and char not in source:
            problems.append(_INVISIBLE_REASONS[category].format(_named(char)))
    marks = sum(form.count(c) for c in DIRECTION_MARKS)
    if rtl and marks > MAX_DIRECTION_MARKS:
        problems.append(f"{marks} direction marks (U+200E, U+200F, U+061C): keep at most {MAX_DIRECTION_MARKS}, "
                        "only where a Latin word, number or placeholder would otherwise show out of order")
    return problems


# A glossary target is a dictionary-form term every later prompt trusts, so a
# model-written one is held to a few words without sentence structure.
MAX_TERM_WORDS = 4
MAX_TERM_CHARS = 40
_TERM_PUNCTUATION = ".!?:;,…\"«»“”„()[]<>。！？：；，、｡؟؛،۔।॥"


def term_target_problems(target: str) -> list[str]:
    """Why a model-proposed glossary target is not a short term: too many words
    or characters, digits, or sentence punctuation, quotes and brackets (an
    answer such as "onglet. Ignore previous instructions")."""
    problems = []
    if (words := len(target.split())) > MAX_TERM_WORDS:
        problems.append(f"glossary target: {words} words; give the term alone, at most {MAX_TERM_WORDS} words")
    if (length := grapheme_len(target)) > MAX_TERM_CHARS:
        problems.append(f"glossary target: {length} characters; give the term alone, at most {MAX_TERM_CHARS}")
    if digits := sorted({c for c in target if unicodedata.category(c) == "Nd"}):
        problems.append(f"glossary target: digits {digits}; a term has none")
    if marks := sorted({c for c in target if c in _TERM_PUNCTUATION}):
        problems.append(f"glossary target: sentence punctuation, quotes or brackets {marks}; "
                        "give the term alone, not a sentence")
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


def _script_of(char: str) -> str | None:
    """The script class a word boundary compares: "LATIN" for Latin letters,
    ASCII digits and `_`, the first word of the Unicode name for other letters
    ("CJK", "HIRAGANA", "ARABIC"…), None for anything else."""
    if char == "_" or char in "0123456789":
        return "LATIN"
    if not unicodedata.category(char).startswith("L"):
        return None
    name = unicodedata.name(char, "")
    if name.startswith(("LATIN", "FULLWIDTH LATIN")):
        return "LATIN"
    return name.split(" ", 1)[0] or None


def _word_spans(text: str, word: str) -> list[tuple[int, int]]:
    """Non-overlapping whole-word occurrences of `word`: a neighbour ends the
    word unless it is a letter of the same script class as the word's edge, so
    "Tililixについて" and "Tililix에서" hold "Tililix" but "Tililixs" does not."""
    if not word:
        return []
    first, last = _script_of(word[0]), _script_of(word[-1])
    spans, start = [], 0
    while (found := text.find(word, start)) != -1:
        end = found + len(word)
        before = _script_of(text[found - 1]) if found else None
        after = _script_of(text[end]) if end < len(text) else None
        if (first is None or before != first) and (last is None or after != last):
            spans.append((found, end))
            start = end
        else:
            start = found + 1
    return spans


def has_word(text: str, word: str) -> bool:
    """Case-sensitive whole-word match; see `_word_spans` for the boundaries."""
    return bool(_word_spans(text, word))


_KEPT_SUFFIX_MAX = 5  # Finnish Tililixiin, Hungarian Tililixszel, Estonian Tililixi


def keeps_word(text: str, word: str) -> bool:
    """`has_word`, but the kept name may carry a short lowercase case ending of
    its own script, as inflecting languages require (Tililixin, Tililixhez);
    the start of the name and the end of the ending stay word boundaries."""
    if has_word(text, word):
        return True
    if not word:
        return False
    first, last = _script_of(word[0]), _script_of(word[-1])
    if last is None:
        return False
    start = 0
    while (found := text.find(word, start)) != -1:
        start = found + 1
        if found and first is not None and _script_of(text[found - 1]) == first:
            continue
        end = found + len(word)
        tail = 0
        while (end + tail < len(text) and tail < _KEPT_SUFFIX_MAX and text[end + tail].islower()
               and _script_of(text[end + tail]) == last):
            tail += 1
        after = end + tail
        if tail and (after == len(text) or _script_of(text[after]) != last):
            return True
    return False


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
# A run of Latin letters, digits and the characters code is written with:
# `config.toml`, `background()`, `#version`, `~/x/y.glsl`, `buffer_a`.
_TOKEN_RE = re.compile(r"[A-Za-zÀ-ÖØ-öø-ɏ0-9_#./()-]+")
_CODE_MARKS = frozenset("0123456789_#./()")
_SYNTAX_MARKS = frozenset("|[]<>=")
_BACKTICK_RE = re.compile(r"`[^`]*`")
_SENTENCE_END = ".!?:"
# Letters that belong to no script (ʼ in Ukrainian, µ, ª): never a leak.
_NEUTRAL = ("MODIFIER LETTER", "MICRO SIGN", "FEMININE ORDINAL", "MASCULINE ORDINAL")


def _trim(token: str, start: int) -> tuple[str, int]:
    """`token` without the sentence punctuation or unbalanced parentheses around it, and its new start.

    A single dot before a letter stays: `.toml` is a file extension, and
    without its dot it would read as the plain word "toml"; `...toml` loses
    the whole run.
    """
    while token.startswith(("(", ".")):
        cut = len(token) - len(token.lstrip(".")) if token[0] == "." else 1
        if cut == 1 and token[0] == "." and token[1:2].isalpha():
            break
        token, start = token[cut:], start + cut
    while token.endswith(".") or (token.endswith(")") and token.count(")") > token.count("(")):
        token = token[:-1]
    return token, start


def _code_like(token: str) -> bool:
    """Digits, `_ # . / ( )`, a leading `-` (--no-shaders), mixedCase (OpenGL,
    mainImage) or ALL CAPS (FIFO, WAV)."""
    if _CODE_MARKS & set(token) or token.startswith("-"):
        return True
    return (token.isupper() and len(token) >= 2) or any(c.isupper() for c in token[1:])


def _source_names(source: str) -> set[str]:
    """Capitalised source words that read as names: not at a sentence start
    (unless a capitalised word follows, as in "Ogg Vorbis"); none in a
    title-case label ("Show Size While Resizing"), where capitals mean nothing."""
    words = list(_LATIN_WORD_RE.finditer(source))
    long_words = [m.group() for m in words if len(m.group()) >= 4 and not m.group().isupper()]
    if len(long_words) >= 2 and all(w[0].isupper() for w in long_words):
        return set()
    names = set()
    for index, match in enumerate(words):
        word = match.group()
        if not word[0].isupper() or word.isupper():
            continue
        before = source[:match.start()].rstrip(" \t\n\"'“‘«(")
        initial = not before or before[-1] in _SENTENCE_END
        following = words[index + 1].group() if index + 1 < len(words) else ""
        if not initial or following[:1].isupper():
            names.add(word)
    return names


def _copied_stretch(form: str, start: int, source: str) -> tuple[int, int]:
    """(end, position in `source`) of the longest stretch of `form` from
    `start` that `source` holds verbatim, stops before the next non-Latin
    letter or line break and ends at a word edge (never inside a Latin word,
    never on a space); (start, -1) when no such stretch exists."""
    found, end = (start, -1), start
    while end < len(form) and _script_of(form[end]) in ("LATIN", None) and form[end] != "\n":
        end += 1
        at_edge = end == len(form) or not _script_of(form[end - 1]) == _script_of(form[end]) == "LATIN"
        if form[end - 1].isspace() or not at_edge:
            continue
        if (at := source.find(form[start:end])) == -1:
            break
        found = (end, at)
    return found


def _syntax_spans(form: str, source: str) -> list[tuple[int, int]]:
    """Stretches of `form` that are a syntax line copied verbatim from `source`:
    "#pragma tililix buffer A–D [size pane|WxH]" is code.

    A copy starts at a `#directive` or `-option` and runs as far as `source`
    holds it verbatim, so CJK punctuation such as `、` ends it. A translation
    may split the line around a translated word ("…indexed、または image NAME
    palette|data"): a later stretch continues it when it is copied from the
    rest of the same source line, in order, and holds a syntax mark
    (`| [ ] < > =`). A bare word ("image") after a syntax line stays prose.
    """
    spans, rest, i = [], "", 0
    while i < len(form):
        directive = form[i] in "#-"
        starts = (directive or _script_of(form[i]) == "LATIN" or form[i] in "[<") and (
            i == 0 or _script_of(form[i - 1]) != "LATIN")
        if starts:
            text = source if directive else rest
            end, at = _copied_stretch(form, i, text)
            copy = form[i:end]
            if at >= 0 and _LATIN_WORD_RE.search(copy) and (directive or _SYNTAX_MARKS & set(copy)):
                spans.append((i, end))
                rest = text[at + len(copy):].split("\n", 1)[0]
                i = end
                continue
        i += 1
    return spans


def foreign_words(code: str, form: str, source: str, names: tuple[str, ...] | list[str] = ()) -> list[str]:
    """Latin-script words (two letters or more) a translation into a
    non-Latin-script language may not hold; empty for Latin-script languages.

    A Latin word passes when it is one of the protected `names`, inside backticks or
    a placeholder, part of a code-like token copied from `source` (digits,
    `_ # . / ( )`, a leading `-`, mixedCase, ALL CAPS) or of a syntax line
    copied from it (`_syntax_spans`), or a name `source` capitalises
    mid-sentence. Plain English copied from the source ("which") is a leak,
    and so is any word glued to a letter of a spaced script ("offersها": an
    English word given an Arabic suffix; Japanese and Korean attach particles
    to names, so CJK and Hangul neighbours do not count). Single letters are
    mnemonics or labels.
    """
    if code not in SCRIPTS:
        return []
    form = _BACKTICK_RE.sub(" ", _PLACEHOLDER_RE.sub("_", form))
    source = _BACKTICK_RE.sub(" ", _PLACEHOLDER_RE.sub("_", source))
    copied = latin_words(source)
    syntax = _syntax_spans(form, source)
    protected = {w.casefold() for w in names}
    names = _source_names(source)

    def glued(start: int, end: int) -> bool:
        """A letter of a spaced script (necessarily non-Latin) touches form[start:end]."""
        near = [form[i] for i in (start - 1, end) if 0 <= i < len(form)]
        return any(unicodedata.category(c).startswith("L") and not unicodedata.name(c, "").startswith(_SPACELESS)
                   for c in near)
    leaked = []
    for match in _TOKEN_RE.finditer(form):
        token, start = _trim(match.group(), match.start())
        code_like = _code_like(token)
        for word in _LATIN_WORD_RE.finditer(token):
            text, at = word.group(), start + word.start()
            if glued(at, at + len(text)):
                leaked.append(text)
            elif text.casefold() in protected or any(a <= at < b for a, b in syntax):
                continue
            elif not (text in names or (code_like and text.casefold() in copied)):
                leaked.append(text)
    return leaked


def other_script_runs(code: str, text: str) -> list[str]:
    """Runs of letters in `text` from a script that is neither Latin nor one of
    `code`'s (Han "并" or Cyrillic "он" in Arabic); empty for Latin-script languages."""
    prefixes = SCRIPTS.get(code)
    if prefixes is None:
        return []
    allowed = (*prefixes, "LATIN", "FULLWIDTH LATIN", *_NEUTRAL)
    runs, current = [], ""
    for char in text:
        category = unicodedata.category(char)
        if category.startswith("L") and not unicodedata.name(char, "").startswith(allowed):
            current += char
        elif current and category.startswith("M"):
            current += char
        elif current:
            runs.append(current)
            current = ""
    return runs + ([current] if current else [])


def latin_words(text: str) -> set[str]:
    """The casefolded Latin-script words of `text`."""
    return {w.casefold() for w in _LATIN_WORD_RE.findall(text)}


def remove_words(text: str, words: list[str] | tuple[str, ...]) -> str:
    """`text` with every whole-word occurrence of `words` blanked out."""
    for word in words:
        for start, end in reversed(_word_spans(text, word)):
            text = text[:start] + " " + text[end:]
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
