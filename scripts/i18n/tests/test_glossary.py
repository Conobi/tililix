import tomllib

import pytest

from i18nlib.glossary import (
    GlossaryEditError, clean_target, glossary_entry, insert_targets, missing_terms, pick_reference,
)
from i18nlib.references import Ref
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


def test_pick_reference_prefers_exact_and_most_common():
    refs = [Ref("gtk40", "Tab", "Onglet"), Ref("gtk40", "tab", "onglet"), Ref("nautilus", "tab", "onglet"),
            Ref("gtk40", "_Window", "_Fenêtre"), Ref("x", "Paste", "Coller(_P)")]
    assert pick_reference(refs, "tab") == "onglet"
    assert pick_reference(refs, "window") == "Fenêtre"
    assert pick_reference(refs, "paste") == "Coller"
    assert pick_reference(refs, "shader") is None


def test_clean_target():
    assert clean_target("_Préférences…") == "Préférences"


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
