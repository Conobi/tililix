import pytest

from i18nlib.export import Target, batches, build_request, export, needs_translation, plural_forms_for
from i18nlib.languages import Language
from i18nlib.model import entry_key, machine_tag, note_hash
from i18nlib.notes import NoteError
from i18nlib.plural import PluralError, parse_plural_forms
from i18nlib.references import ReferenceIndex, Ref
from i18nlib.schema import REQUEST
from catalogs import catalog, entry

FR = Language("fr", "French", "formal", "normal", "ltr", "", 2.0, False, "", (("tab", "onglet"), ("pane", "")))
FR_PLURAL = parse_plural_forms("nplurals=2; plural=(n > 1);")
NOTE = "Translators: [button] Header bar. Does it."


def _tag(msgid, plural=None, note=NOTE, forms=("M",), **changes):
    """A machine tag for `msgid` whose fields match the entry unless overridden by `changes`."""
    fields = {"src": entry_key(None, msgid, plural), "note": note_hash([note])} | changes
    return machine_tag("x/y", "2026-10-19", fields["src"], fields["note"], forms)


def test_selection_rules():
    po = catalog(
        entry("Empty"),
        entry("Fuzzy", msgstr="Flou", flags=["fuzzy"], previous="Fuzz"),
        entry("Fuzzy empty", flags=["fuzzy"]),
        entry("{n} tab", plural="{n} tabs", forms=["{n} onglet", ""], flags=["fuzzy"]),
        entry("Done", msgstr="Fait"),
        entry("Machine ok", msgstr="M", tcomment=_tag("Machine ok")),
        entry("Machine stale note", msgstr="M", tcomment=_tag("Machine stale note", note="old")),
        entry("Machine stale src", msgstr="M", tcomment=_tag("x")),
        entry("Reviewed", msgstr="R", tcomment="tililix-mt: state=reviewed by=ann date=2026-10-19"),
        entry("Reviewed empty", tcomment="tililix-mt: state=reviewed by=ann date=2026-10-19"),
        entry("translator-credits"),
        entry("→ ⇥"),
        entry("{n}", "Translators: [label] Counter. Shows it. {n}: count.", flags=["rust-format"]),
        entry("Obsolete", obsolete=True),
        entry("{n} file", "Translators: [label] L. Counts. {n}: files.", plural="{n} files",
              forms=["{n} fichier", ""], flags=["rust-format"]),
    )
    chosen = [e.msgid for e in po if needs_translation(e)]
    assert chosen == ["Empty", "Fuzzy empty", "Machine stale note", "Machine stale src", "Reviewed empty", "{n}", "{n} file"]


def test_a_hand_edited_tagged_entry_is_never_retranslated():
    stale = {"note": "old"}
    edited = entry("Edited", msgstr="Mine", tcomment=_tag("Edited", forms=("M",), **stale))
    plural = entry("{n} file", "Translators: [label] L. Counts. {n}: files.", plural="{n} files",
                   forms=["{n} fichier", "{n} fichiers!"], flags=["rust-format"],
                   tcomment=_tag("{n} file", "{n} files",
                                 forms=("{n} fichier", "{n} fichiers"), **stale))
    legacy = entry("Legacy", msgstr="Old", tcomment=_tag("x", forms=("Old",)).rsplit(" out=", 1)[0])
    untouched = entry("Untouched", msgstr="M", tcomment=_tag("Untouched", **stale))
    assert [needs_translation(e) for e in (edited, plural, legacy, untouched)] == [False, False, False, True]


def test_a_flagged_machine_translation_is_left_to_people_even_when_stale():
    """Weblate's "Needs editing" on an unchanged text keeps the matching machine tag."""
    stale = {"tcomment": _tag("Close", note="old")}
    assert needs_translation(entry("Close", msgstr="M", **stale))
    assert not needs_translation(entry("Close", msgstr="M", flags=["fuzzy"], **stale))


def test_export_builds_schema_valid_requests_with_targets():
    po = catalog(
        entry("Close the tab", ctxt="tab-menu"),
        entry("Fuzzy", flags=["fuzzy"], previous="Fuzz"),
        entry("{n} file", "Translators: [label] L. Counts. {n}: files.", plural="{n} files", flags=["rust-format"]),
    )
    refs = ReferenceIndex([Ref("gtk40", "Tab", "Onglet")], ["tab"])
    result = export(po, FR_PLURAL, refs)
    first, fuzzy, plural = result.entries
    assert first["msgctxt"] == "tab-menu" and first["references"] == [{"domain": "gtk40", "msgid": "Tab", "msgstr": "Onglet"}]
    assert first["notes"][0]["kind"] == "button" and first["locations"] == ["a.rs:1"]
    assert fuzzy["previous"] == {"msgid": "Fuzz", "msgid_plural": None, "msgstr": []}
    assert plural["plural_slots"] == [{"index": 0, "sample_n": [0, 1]}, {"index": 1, "sample_n": [2, 3, 4]}]
    assert plural["placeholders"] == ["n"]
    assert result.targets[first["key"]] == Target(first["key"], "tab-menu", "Close the tab", None, note_hash([NOTE]))
    request = build_request(FR, FR_PLURAL, "guide", ("Tililix",), result.entries)
    assert REQUEST.errors(request) == []
    assert request["glossary"] == [{"source": "tab", "target": "onglet"}]


def test_bad_notes_stop_export_unless_lenient():
    po = catalog(entry("Broken", "Translators: [knob] A. B."))
    with pytest.raises(NoteError):
        export(po, FR_PLURAL, None)
    assert export(po, FR_PLURAL, None, lenient=True).entries[0]["notes"] == []


def test_batches_respect_count_and_chars():
    entries = [{"msgid": "x" * size, "msgid_plural": None, "notes": []} for size in (5, 5, 5, 50, 5)]
    assert [len(b) for b in batches(entries, 2, 20)] == [2, 1, 1, 1]
    assert [len(b) for b in batches(entries, 10, 1000)] == [5]
    assert batches([], 3, 10) == []


def test_plural_forms_override_and_errors():
    po = catalog(header={"Plural-Forms": "nplurals=2; plural=(n != 1);"})
    assert plural_forms_for(po, FR).source == "nplurals=2; plural=(n != 1);"
    override = Language(**{**FR.__dict__, "plural_forms": "nplurals=1; plural=0;"})
    assert plural_forms_for(po, override).nplurals == 1
    with pytest.raises(PluralError):
        plural_forms_for(catalog(header={"Language": "oc"}), FR)


def test_export_keeps_existing_translations_for_consistency():
    po = catalog(entry("New Tab", ctxt="header-bar", msgstr="Nouvel onglet"), entry("New Tab", ctxt="main-menu"),
                 entry("Old", msgstr="Vieux", flags=["fuzzy"]),
                 entry("{n} file", "Translators: [label] L. Counts. {n}: files.", plural="{n} files",
                       forms=["{n} fichier", "{n} fichiers"], flags=["rust-format"]))
    result = export(po, FR_PLURAL, None)
    assert result.known == [{"key": entry_key("header-bar", "New Tab", None), "msgctxt": "header-bar",
                             "msgid": "New Tab", "msgstr": ["Nouvel onglet"], "surface": "[button] Header bar."}]
    request = build_request(FR, FR_PLURAL, "guide", (), result.entries)
    assert request["already_used"] == [] and REQUEST.errors(request) == []
