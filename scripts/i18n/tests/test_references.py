import subprocess

from i18nlib.references import ReferenceIndex, Ref, load_references, normalise


def test_normalise():
    assert normalise("_Close Tab…") == "close tab"
    assert normalise("Name:") == "name"
    assert normalise("Save As...") == "save as"


def test_lookup_exact_then_terms_capped():
    refs = [Ref("gtk40", "_Cancel", "_Annuler"), Ref("gtk40", "Close Tab", "Fermer l'onglet"),
            Ref("nautilus", "New Tab", "Nouvel onglet"), Ref("gtk40", "Tab", "Onglet")]
    index = ReferenceIndex(refs, ["tab"])
    assert index.lookup("Cancel") == [refs[0]]
    found = index.lookup("Close the tab…")
    assert found[0] == refs[3]  # shortest term match first
    assert len(found) == 3
    assert len(ReferenceIndex(refs * 5, ["tab"]).lookup("Tab")) <= 8


def test_load_references_reads_installed_mo(tmp_path):
    po = tmp_path / "gtk40.po"
    po.write_text('msgid ""\nmsgstr "Content-Type: text/plain; charset=UTF-8\\n"\n\n'
                  'msgid "_Cancel"\nmsgstr "_Annuler"\n\nmsgid "Untranslated"\nmsgstr ""\n', encoding="utf-8")
    out = tmp_path / "fr" / "LC_MESSAGES"
    out.mkdir(parents=True)
    subprocess.run(["msgfmt", "-o", str(out / "gtk40.mo"), str(po)], check=True)
    assert load_references(tmp_path, "fr", ["gtk40", "absent"]) == [Ref("gtk40", "_Cancel", "_Annuler")]
