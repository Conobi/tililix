import re

import pytest

from i18nlib.export import is_machine
from i18nlib.model import out_hash
from i18nlib.tags import drop_human_tags, fill_missing_out, with_out
from catalogs import catalog, entry, machine_entry


def _with(entry_, old, new):
    """`entry_` with `old` replaced by `new` in its tag line."""
    entry_.tcomment = entry_.tcomment.replace(old, new)
    return entry_


def test_an_untouched_entry_is_machine():
    assert is_machine(machine_entry("New Tab", "Nouvel onglet"))
    assert is_machine(machine_entry("{n} file", "{n} fichier", "{n} fichiers", plural="{n} files"))
    assert is_machine(machine_entry("Close", "Fermer", ctxt="tab-menu"))


def test_a_hand_edited_entry_is_human():
    edited = machine_entry("New Tab", "Nouvel onglet")
    edited.msgstr = "Nouvel onglet !"
    assert not is_machine(edited)


def test_one_edited_plural_form_makes_the_entry_human():
    for slot in (0, 1):
        edited = machine_entry("{n} file", "{n} fichier", "{n} fichiers", plural="{n} files")
        edited.msgstr_plural[slot] += "."
        assert not is_machine(edited)


def test_an_identical_rewrite_stays_machine():
    rewritten = machine_entry("New Tab", "Nouvel onglet")
    rewritten.msgstr = "Nouvel onglet"
    assert is_machine(rewritten)


def test_a_cleared_msgstr_is_human():
    cleared = machine_entry("New Tab", "Nouvel onglet")
    cleared.msgstr = ""
    assert not is_machine(cleared)


@pytest.mark.parametrize("bad", ["zz", "0" * 16, out_hash(["Nouvel onglet"]).upper(), out_hash(["Nouvel onglet"])[:8]])
def test_a_malformed_or_wrong_out_is_human(bad):
    tagged = machine_entry("New Tab", "Nouvel onglet")
    tagged.tcomment = re.sub(r"out=\S+", f"out={bad}", tagged.tcomment)
    assert not is_machine(tagged)


def test_an_empty_out_makes_the_tag_malformed_and_the_entry_human():
    tagged = machine_entry("New Tab", "Nouvel onglet")
    tagged.tcomment = re.sub(r"out=\S+", "out=", tagged.tcomment)
    assert not is_machine(tagged)


def test_a_matching_out_with_another_state_is_human():
    reviewed = _with(machine_entry("New Tab", "Nouvel onglet"), "state=machine", "state=reviewed")
    assert not is_machine(reviewed)


def test_a_tag_without_out_is_not_machine_until_migrated():
    legacy = machine_entry("New Tab", "Nouvel onglet")
    legacy.tcomment = re.sub(r" out=\S+", "", legacy.tcomment)
    assert not is_machine(legacy)


def test_untagged_and_garbage_tags_are_human():
    assert not is_machine(entry("New Tab", msgstr="Nouvel onglet"))
    assert not is_machine(entry("New Tab", msgstr="Nouvel onglet", tcomment="tililix-mt: garbage"))


def test_untouched_entries_keep_their_tag():
    po = catalog(machine_entry("New Tab", "Nouvel onglet"),
                 machine_entry("{n} file", "{n} fichier", "{n} fichiers", plural="{n} files"),
                 machine_entry("Close", "Fermer", ctxt="tab-menu"),
                 entry("Plain", msgstr="Simple"))
    before = [e.tcomment for e in po]
    assert drop_human_tags(po) == 0
    assert [e.tcomment for e in po] == before


def test_an_edited_entry_loses_its_tag_and_keeps_its_text_and_other_comments():
    edited = machine_entry("New Tab", "Nouvel onglet")
    edited.tcomment = "keep me\n" + edited.tcomment
    edited.msgstr = "Nouvel onglet !"
    po = catalog(edited, machine_entry("Quit", "Quitter"))
    assert drop_human_tags(po) == 1
    assert edited.tcomment == "keep me" and edited.msgstr == "Nouvel onglet !"
    assert "tililix-mt" in po[1].tcomment


def test_one_edited_plural_form_drops_the_tag():
    edited = machine_entry("{n} file", "{n} fichier", "{n} fichiers", plural="{n} files")
    edited.msgstr_plural[1] = "{n} dossiers"
    assert drop_human_tags(catalog(edited)) == 1 and edited.tcomment == ""


@pytest.mark.parametrize("make", [
    lambda e: re.sub(r"out=\S+", "out=zz", e.tcomment),
    lambda e: re.sub(r"out=\S+", "out=", e.tcomment),
    lambda e: e.tcomment.replace("state=machine", "state=reviewed"),
    lambda e: "tililix-mt: garbage",
    lambda e: e.tcomment.replace("state=machine", "state=human"),
])
def test_every_other_tagged_entry_is_human_and_loses_its_tag(make):
    tagged = machine_entry("New Tab", "Nouvel onglet")
    tagged.tcomment = make(tagged)
    assert drop_human_tags(catalog(tagged)) == 1
    assert tagged.tcomment == "" and tagged.msgstr == "Nouvel onglet"


def test_a_legacy_machine_tag_without_out_is_spared_until_migrated():
    legacy = machine_entry("New Tab", "Nouvel onglet")
    legacy.tcomment = re.sub(r" out=\S+", "", legacy.tcomment)
    before = legacy.tcomment
    assert drop_human_tags(catalog(legacy)) == 0 and legacy.tcomment == before


def test_fuzzy_and_obsolete_entries_are_left_untouched():
    fuzzy = machine_entry("Fuzzy", "Flou", flags=["fuzzy"])
    fuzzy.msgstr = "Flou edited"
    obsolete = machine_entry("Gone", "Parti", obsolete=True)
    obsolete.msgstr = "Parti edited"
    po = catalog(fuzzy, obsolete)
    before = [e.tcomment for e in po]
    assert drop_human_tags(po) == 0 and [e.tcomment for e in po] == before


def test_only_the_edited_msgctxt_entry_is_dropped():
    a = machine_entry("Close", "Fermer", ctxt="tab-menu")
    b = machine_entry("Close", "Fermer", ctxt="window-menu")
    b.msgstr = "Clore"
    assert drop_human_tags(catalog(a, b)) == 1
    assert "tililix-mt" in a.tcomment and b.tcomment == ""


def test_dropping_is_idempotent():
    edited = machine_entry("New Tab", "Nouvel onglet")
    edited.msgstr = "Autre"
    po = catalog(edited)
    assert drop_human_tags(po) == 1 and drop_human_tags(po) == 0


def _legacy(entry_):
    """`entry_` with the `out` of its tag removed, as the tags of the existing catalogues are."""
    entry_.tcomment = re.sub(r" out=\S+", "", entry_.tcomment)
    return entry_


def test_migration_fills_out_in_place_and_the_entry_becomes_machine():
    single = _legacy(machine_entry("New Tab", "Nouvel onglet"))
    plural = _legacy(machine_entry("{n} file", "{n} fichier", "{n} fichiers", plural="{n} files"))
    ctxt_a = _legacy(machine_entry("Close", "Fermer", ctxt="tab-menu"))
    ctxt_b = _legacy(machine_entry("Close", "Clore", ctxt="window-menu"))
    single.tcomment = "keep me\n" + single.tcomment
    po = catalog(single, plural, ctxt_a, ctxt_b)
    assert fill_missing_out(po) == (4, 0)
    assert all(is_machine(e) for e in po)
    assert single.tcomment.startswith("keep me\ntililix-mt: state=machine ")
    assert single.tcomment.endswith(f" out={out_hash(['Nouvel onglet'])}")


def test_migration_is_idempotent():
    po = catalog(_legacy(machine_entry("New Tab", "Nouvel onglet")))
    fill_missing_out(po)
    after = [e.tcomment for e in po]
    assert fill_missing_out(po) == (0, 0) and [e.tcomment for e in po] == after


def test_migration_trusts_a_text_edited_before_it():
    edited = _legacy(machine_entry("New Tab", "Nouvel onglet"))
    edited.msgstr = "Nouvel onglet à moi"
    fill_missing_out(catalog(edited))
    assert is_machine(edited)


def test_migration_never_rewrites_an_existing_out_even_a_wrong_one():
    wrong = machine_entry("New Tab", "Nouvel onglet")
    wrong.msgstr = "Autre"
    before = wrong.tcomment
    assert fill_missing_out(catalog(wrong)) == (0, 0) and wrong.tcomment == before


def test_migration_skips_fuzzy_obsolete_incomplete_and_non_machine_tags():
    fuzzy = _legacy(machine_entry("Fuzzy", "Flou", flags=["fuzzy"]))
    obsolete = _legacy(machine_entry("Gone", "Parti", obsolete=True))
    empty = _legacy(machine_entry("Empty", "Vide"))
    empty.msgstr = ""
    half = _legacy(machine_entry("{n} file", "{n} fichier", "{n} fichiers", plural="{n} files"))
    half.msgstr_plural[1] = ""
    reviewed = entry("Reviewed", msgstr="R", tcomment="tililix-mt: state=reviewed by=ann date=2026-10-19")
    garbage = entry("Garbage", msgstr="G", tcomment="tililix-mt: garbage")
    po = catalog(fuzzy, obsolete, empty, half, reviewed, garbage)
    before = [e.tcomment for e in po]
    assert fill_missing_out(po) == (0, 4) and [e.tcomment for e in po] == before


def test_with_out_only_touches_the_first_tag_line():
    assert with_out("a\ntililix-mt: state=machine\nb", "ff") == "a\ntililix-mt: state=machine out=ff\nb"
