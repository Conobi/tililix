"""Language-code and gettext-domain validation; every path built from one goes through here."""

import re

CODE_PATTERN = r"[a-z]{2,3}(?:_[A-Z]{2})?(?:@[a-z]+)?"
_CODE_RE = re.compile(CODE_PATTERN)
_DOMAIN_RE = re.compile(r"[A-Za-z0-9][A-Za-z0-9_+-]*(?:\.[A-Za-z0-9_+-]+)*")


class CodeError(ValueError):
    """A language code is malformed and must not reach a path."""


def checked_code(code: str) -> str:
    """Return `code` unchanged, or raise before it can become a path component."""
    if not isinstance(code, str) or not _CODE_RE.fullmatch(code):
        raise CodeError(f"invalid language code {code!r}")
    return code


def checked_domain(domain: str) -> str:
    """Return a gettext domain such as `vte-2.91` unchanged; raise if it could leave LC_MESSAGES.

    No `/`, no leading `.`, no empty or `..` segment.
    """
    if not isinstance(domain, str) or not _DOMAIN_RE.fullmatch(domain):
        raise CodeError(f"invalid reference domain {domain!r}")
    return domain
