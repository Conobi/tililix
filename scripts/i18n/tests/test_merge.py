from datetime import datetime, timezone

from hypothesis import given
from hypothesis import strategies as st

from i18nlib.export import export, forms_of
from i18nlib.merge import apply_translations
from i18nlib.model import out_hash, parse_tag
from i18nlib.plural import parse_plural_forms
from catalogs import catalog, entry, machine_entry

NOW = datetime(2026, 10, 19, 12, 30, tzinfo=timezone.utc)
FR_PLURAL = parse_plural_forms("nplurals=2; plural=(n > 1);")


def test_merge_sets_forms_drops_previous_and_tags():
    po = catalog(
        entry("Fuzzy", flags=["fuzzy", "rust-format"], previous="Fuzz", tcomment="keep"),
        entry("{n} file", "Translators: [label] L. Counts. {n}: files.", plural="{n} files", flags=["rust-format"]),
    )
    result = export(po, FR_PLURAL, None)
    keys = [e["key"] for e in result.entries]
    merged = apply_translations(po, {keys[0]: ["Approximatif"], keys[1]: ["{n} fichier", "{n} fichiers"]},
                                result.targets, "x/y", NOW)
    assert merged.applied == keys and merged.stale == []
    fuzzy, plural = po
    assert fuzzy.msgstr == "Approximatif" and fuzzy.flags == ["rust-format"] and fuzzy.previous_msgid is None
    assert fuzzy.tcomment.startswith("keep\n")
    assert parse_tag(fuzzy.tcomment) == {"state": "machine", "model": "x/y", "date": "2026-10-19",
                                         "src": keys[0], "note": result.targets[keys[0]].note,
                                         "out": out_hash(["Approximatif"])}
    assert parse_tag(plural.tcomment)["out"] == out_hash(["{n} fichier", "{n} fichiers"])
    assert forms_of(plural) == ["{n} fichier", "{n} fichiers"]
    assert po.metadata["PO-Revision-Date"] == "2026-10-19 12:30+0000"


def test_a_partly_translated_plural_keeps_the_persons_forms_and_stays_human():
    half = machine_entry("{n} file", "{n} a", "{n} b", plural="{n} files",
                         note="Translators: [label] L. Counts. {n}: files.")
    half.msgstr_plural = {0: "{n} fiche", 1: ""}
    po = catalog(half)
    result = export(po, FR_PLURAL, None)
    assert result.entries[0]["previous"]["msgstr"] == ["{n} fiche", ""]
    apply_translations(po, {result.entries[0]["key"]: ["{n} fichier", "{n} fichiers"]}, result.targets, "x/y", NOW)
    assert forms_of(half) == ["{n} fiche", "{n} fichiers"]
    assert parse_tag(half.tcomment) is None and export(po, FR_PLURAL, None).entries == []


def test_entries_gone_since_export_are_stale():
    po = catalog(entry("Old"))
    result = export(po, FR_PLURAL, None)
    po.remove(po[0])
    po.append(entry("New"))
    merged = apply_translations(po, {result.entries[0]["key"]: ["Vieux"]}, result.targets, "x/y", NOW)
    assert merged.stale == [result.entries[0]["key"]] and merged.applied == []
    assert "PO-Revision-Date" not in po.metadata


# ---- export/merge idempotence over generated catalogues ----

MSGIDS = st.text(alphabet="abcdefgh XYZ", min_size=1, max_size=8).filter(lambda s: s.strip())
STATES = st.sampled_from(["empty", "fuzzy", "done", "machine-stale", "reviewed"])


@given(st.lists(st.tuples(MSGIDS, st.booleans(), STATES), max_size=8, unique_by=lambda t: (t[0], t[1])))
def test_identity_merge_then_export_selects_nothing(specs):
    entries = []
    for msgid, is_plural, state in specs:
        kwargs = {"tcomment": "tililix-mt: state=machine model=x/y date=d src=0000000000000000 note=0"
                  if state == "machine-stale" else
                  "tililix-mt: state=reviewed by=ann date=d" if state == "reviewed" else ""}
        filled = state != "empty"
        if is_plural:
            entries.append(entry(msgid + " {n}", "Translators: [label] L. P. {n}: count.", plural=msgid + " {n}s",
                                 forms=["a {n}", "b {n}"] if filled else None, flags=["rust-format"]
                                 + (["fuzzy"] if state == "fuzzy" else []), **kwargs))
        else:
            entries.append(entry(msgid, msgstr="t" if filled else "", flags=["fuzzy"] if state == "fuzzy" else [],
                                 **kwargs))
    po = catalog(*entries)
    first = export(po, FR_PLURAL, None)
    identity = {e["key"]: [e["msgid"]] if e["msgid_plural"] is None else [e["msgid"], e["msgid_plural"]]
                for e in first.entries}
    apply_translations(po, identity, first.targets, "x/y", NOW)
    assert export(po, FR_PLURAL, None).entries == []
    assert all("fuzzy" not in e.flags for e in po if parse_tag(e.tcomment) and parse_tag(e.tcomment)["state"] == "machine")


def test_merge_sweeps_the_tags_of_hand_edited_entries_but_not_fuzzy_ones():
    edited = machine_entry("Edited", "Mine")
    edited.msgstr = "Mine, changed"
    fuzzy = machine_entry("Fuzzy", "Flou", flags=["fuzzy"])
    fuzzy.msgstr = "Flou, changed"
    fuzzy_tag = fuzzy.tcomment
    po = catalog(edited, fuzzy, entry("Fresh"))
    result = export(po, FR_PLURAL, None)
    key = next(e["key"] for e in result.entries if e["msgid"] == "Fresh")
    apply_translations(po, {key: ["Frais"]}, result.targets, "x/y", NOW)
    assert edited.tcomment == "" and edited.msgstr == "Mine, changed"
    assert "fuzzy" in fuzzy.flags and fuzzy.tcomment == fuzzy_tag
    assert parse_tag(po[2].tcomment)["out"] == out_hash(["Frais"])
