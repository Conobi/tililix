import tomllib

import pytest

from i18nlib.glossary import (
    GlossaryEditError, glossary_entry, insert_targets, missing_terms,
)
from i18nlib.references import Ref, ReferenceIndex
from i18nlib.schema import ENTRY

TOML = """\
[defaults]
do_not_translate = ["Tililix"]

# French
[lang.fr]
name = "French"
formality = "formal"
confidence = "normal"
direction = "ltr"

[lang.fr.glossary]
pane = "panneau"   # kept
tab = ""

[lang.de]
name = "German"
formality = "formal"
confidence = "normal"
direction = "ltr"
"""


def test_missing_terms_keeps_order_and_skips_filled():
    assert missing_terms(("pane", "tab", "window"), (("pane", "panneau"), ("tab", ""), ("extra", ""))) == [
        "tab", "window", "extra"]


def test_glossary_entry_asks_for_the_running_text_form():
    purpose = glossary_entry("tab", None)["notes"][0]["purpose"]
    assert "middle of a sentence" in purpose and "not as a button or menu label" in purpose


def test_glossary_entry_offers_reference_translations_as_suggestions():
    refs = [Ref("gtk40", "Tab", "Onglet"), Ref("gtk40", "Window", "Fenêtre")]
    entry = glossary_entry("tab", ReferenceIndex(refs, ["tab", "window"]))
    assert entry["references"] == [{"domain": "gtk40", "msgid": "Tab", "msgstr": "Onglet"}]


def test_glossary_entry_is_a_valid_request_entry():
    entry = glossary_entry("colour scheme", None)
    assert ENTRY.errors(entry) == [] and entry["msgctxt"] == "glossary"


def test_fill_existing_table_keeps_comments_and_other_values():
    out = insert_targets(TOML, "fr", {"tab": "onglet", "window": "fenêtre", "colour scheme": "jeu de couleurs"})
    assert 'pane = "panneau"   # kept' in out and "# French" in out
    assert tomllib.loads(out)["lang"]["fr"]["glossary"] == {
        "pane": "panneau", "tab": "onglet", "window": "fenêtre", "colour scheme": "jeu de couleurs"}
    assert '"colour scheme" = "jeu de couleurs"' in out


def test_creates_the_table_inside_the_language_block():
    out = insert_targets(TOML, "de", {"pane": "Bereich"})
    data = tomllib.loads(out)
    assert data["lang"]["de"]["glossary"] == {"pane": "Bereich"}
    assert data["lang"]["fr"]["glossary"]["pane"] == "panneau"


def test_never_overwrites_a_filled_target():
    out = insert_targets(TOML, "fr", {"pane": "volet"})
    assert tomllib.loads(out)["lang"]["fr"]["glossary"]["pane"] == "panneau"


def test_unknown_language_is_refused():
    with pytest.raises(GlossaryEditError):
        insert_targets(TOML, "it", {"pane": "riquadro"})


def test_injection_in_a_target_stays_a_string():
    out = insert_targets(TOML, "de", {"pane": 'x"\n[defaults]\nevil = 1'})
    assert tomllib.loads(out)["lang"]["de"]["glossary"]["pane"] == 'x"\n[defaults]\nevil = 1'
