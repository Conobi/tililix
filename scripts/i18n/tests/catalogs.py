"""Small catalogue builders shared by the export, merge and pipeline tests."""

import polib

from i18nlib.model import entry_key, machine_tag, note_hash

FR_HEADER = {
    "Project-Id-Version": "tililix", "Language": "fr", "MIME-Version": "1.0",
    "Content-Type": "text/plain; charset=UTF-8", "Content-Transfer-Encoding": "8bit",
    "Plural-Forms": "nplurals=2; plural=(n > 1);",
}


def entry(msgid, note="Translators: [button] Header bar. Does it.", *, plural=None, msgstr="",
          forms=None, ctxt=None, flags=(), tcomment="", previous=None, obsolete=False, nplurals=2):
    """A po entry with a valid note; plural entries get `nplurals` empty forms unless `forms` is set."""
    e = polib.POEntry(msgid=msgid, msgctxt=ctxt, comment=note, occurrences=[("a.rs", "1")],
                      flags=list(flags), tcomment=tcomment, obsolete=obsolete)
    if plural is not None:
        e.msgid_plural = plural
        e.msgstr_plural = dict(enumerate(forms or [""] * nplurals))
    else:
        e.msgstr = msgstr
    if previous:
        e.previous_msgid = previous
    return e


def catalog(*entries, header=None):
    """A POFile with a French header (or `header`) holding `entries`."""
    po = polib.POFile(wrapwidth=0)
    po.metadata = dict(header or FR_HEADER)
    for e in entries:
        po.append(e)
    return po


def machine_entry(msgid, *forms, ctxt=None, plural=None, note="Translators: [button] Header bar. Does it.", **kwargs):
    """An entry as the pipeline writes it: `forms` as msgstr and a matching machine tag (`kwargs` go to `entry`)."""
    tag = machine_tag("x/y", "2026-10-19", entry_key(ctxt, msgid, plural), note_hash([note]), forms)
    if plural is None:
        return entry(msgid, note, msgstr=forms[0], ctxt=ctxt, tcomment=tag, **kwargs)
    return entry(msgid, note, plural=plural, forms=list(forms), ctxt=ctxt, tcomment=tag, **kwargs)
