"""Tag upkeep on a loaded po (pure, in memory): drop the tags of hand-edited
entries, and give legacy machine tags their `out` hash (`migrate-tags`).

Fuzzy and obsolete (`#~`) entries are never touched by either.
"""

from .export import forms_of, is_machine
from .model import TAG_PREFIX, out_hash, parse_tag, remove_tag


def _is_legacy(tcomment: str | None) -> bool:
    """A parseable `state=machine` tag with no `out` key, written before `out` existed."""
    tag = parse_tag(tcomment)
    return tag is not None and tag.get("state") == "machine" and "out" not in tag


def _is_tagged(tcomment: str | None) -> bool:
    """Any `tililix-mt:` line, parseable or not."""
    return any(line.startswith(TAG_PREFIX) for line in (tcomment or "").splitlines())


def drop_human_tags(po) -> int:
    """Remove the tag line of every tagged entry that is not machine (`is_machine`); returns how many.

    A legacy `state=machine` tag without `out` is spared: it is waiting for `migrate-tags`, not edited.
    """
    dropped = 0
    for entry in po:
        if entry.obsolete or "fuzzy" in entry.flags:
            continue
        if not _is_tagged(entry.tcomment) or is_machine(entry) or _is_legacy(entry.tcomment):
            continue
        entry.tcomment = remove_tag(entry.tcomment)
        dropped += 1
    return dropped


def with_out(tcomment: str, out: str) -> str:
    """`tcomment` with ` out=<out>` appended to its first `tililix-mt:` line, other lines and order kept."""
    lines, done = [], False
    for line in tcomment.splitlines():
        if not done and line.startswith(TAG_PREFIX):
            line, done = f"{line} out={out}", True
        lines.append(line)
    return "\n".join(lines)


def fill_missing_out(po) -> tuple[int, int]:
    """Give every legacy machine tag the `out` of its current msgstr; returns (filled, skipped).

    Trusts the text as it stands: an entry hand-edited before the migration counts as machine.
    Skipped are legacy tags on fuzzy, obsolete or incomplete (any empty form) entries. Idempotent:
    a tag that has `out`, right or wrong, is never rewritten.
    """
    filled = skipped = 0
    for entry in po:
        if not _is_legacy(entry.tcomment):
            continue
        forms = forms_of(entry)
        if entry.obsolete or "fuzzy" in entry.flags or not forms or not all(forms):
            skipped += 1
            continue
        entry.tcomment = with_out(entry.tcomment, out_hash(forms))
        filled += 1
    return filled, skipped
