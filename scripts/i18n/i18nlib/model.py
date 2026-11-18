"""Entry identity (request key, note hash) and the `tililix-mt` comment tag."""

import hashlib
import re
from collections.abc import Sequence

TAG_PREFIX = "tililix-mt:"
_PAIR_RE = re.compile(r"([a-z][a-z0-9_-]*)=(\S+)")


def entry_key(msgctxt: str | None, msgid: str, msgid_plural: str | None) -> str:
    """First 16 hex digits of SHA-256 over `msgctxt 0x04 msgid 0x00 msgid_plural`."""
    data = f"{msgctxt or ''}\x04{msgid}\x00{msgid_plural or ''}".encode()
    return hashlib.sha256(data).hexdigest()[:16]


def note_hash(raw_notes: Sequence[str]) -> str:
    """SHA-256 prefix of an entry's joined notes (each note's text, joined by '\\n')."""
    return hashlib.sha256("\n".join(raw_notes).encode()).hexdigest()[:16]


def parse_tag(tcomment: str | None) -> dict[str, str] | None:
    """The `key=value` pairs of the entry's `tililix-mt:` line; None when absent or malformed."""
    for line in (tcomment or "").splitlines():
        if line.startswith(TAG_PREFIX):
            words = line[len(TAG_PREFIX) :].split()
            pairs = [_PAIR_RE.fullmatch(word) for word in words]
            if not words or not all(pairs):
                return None
            return {m.group(1): m.group(2) for m in pairs}
    return None


def out_hash(forms: Sequence[str]) -> str:
    """First 16 hex digits of SHA-256 over the unescaped msgstr `forms` joined by NUL (a singular entry is one form)."""
    return hashlib.sha256("\x00".join(forms).encode()).hexdigest()[:16]


def machine_tag(model: str, date: str, src: str, note: str, forms: Sequence[str]) -> str:
    """The tag line written for a machine translation; `out` ties it to `forms`, the msgstr as written,
    so a later edit of the text is detectable."""
    return f"{TAG_PREFIX} state=machine model={model} date={date} src={src} note={note} out={out_hash(forms)}"


def remove_tag(tcomment: str | None) -> str:
    """`tcomment` without its `tililix-mt:` lines (other lines kept); empty when nothing else is left."""
    return "\n".join(line for line in (tcomment or "").splitlines() if not line.startswith(TAG_PREFIX))


def replace_tag(tcomment: str | None, tag: str) -> str:
    """`tcomment` with every `tililix-mt:` line replaced by `tag` (other lines kept)."""
    kept = [line for line in (tcomment or "").splitlines() if not line.startswith(TAG_PREFIX)]
    return "\n".join([*kept, tag])
