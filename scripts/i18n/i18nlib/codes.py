"""Language-code validation; every path built from a code goes through here."""

import re

CODE_PATTERN = r"[a-z]{2,3}(?:_[A-Z]{2})?(?:@[a-z]+)?"
_CODE_RE = re.compile(CODE_PATTERN)


class CodeError(ValueError):
    """A language code is malformed and must not reach a path."""


def checked_code(code: str) -> str:
    """Return `code` unchanged, or raise before it can become a path component."""
    if not isinstance(code, str) or not _CODE_RE.fullmatch(code):
        raise CodeError(f"invalid language code {code!r}")
    return code
