import pytest
from hypothesis import given
from hypothesis import strategies as st

from i18nlib.placeholders import scan
from i18nlib.typography import normalise

NB = " "


@pytest.mark.parametrize("text, expected", [
    ("Voulez-vous le remplacer ?", f"Voulez-vous le remplacer{NB}?"),
    ("Remplacer?", f"Remplacer{NB}?"),
    ("Remplacer ?", f"Remplacer{NB}?"),
    ("Remplacer  !", f"Remplacer{NB}!"),
    ("Vraiment?!", f"Vraiment{NB}?!"),
    ("Erreur: détail", f"Erreur{NB}: détail"),
    ("Erreur : détail", f"Erreur{NB}: détail"),
    ("Fichier ; dossier", f"Fichier{NB}; dossier"),
    ("Taille:", f"Taille{NB}:"),
    ("« {name} »", f"«{NB}{{name}}{NB}»"),
    ("«{name}»", f"«{NB}{{name}}{NB}»"),
    ("« Texte »", f"«{NB}Texte{NB}»"),
    ("Fermer l'onglet", "Fermer l’onglet"),
    ("aujourd'hui", "aujourd’hui"),
    ("Ouvrir l'{name}", "Ouvrir l’{name}"),
    ("Coller pour {app}?", f"Coller pour {{app}}{NB}?"),
    ("<b>Gras</b>?", f"<b>Gras</b>{NB}?"),
    ("Annuler (Échap)?", f"Annuler (Échap){NB}?"),
])
def test_french_typography(text, expected):
    assert normalise("fr", text) == expected


@pytest.mark.parametrize("text, source", [
    (f"Ouvrir ce lien «{NB}{{scheme}}:{NB}»", "Open this “{scheme}:” link"),
    ("Aucune application n’ouvre les liens {scheme}:", "No application opens {scheme}: links"),
    ("Ouvrir les liens mailto: dans {app}", "Open mailto: links in {app}"),
    ("ligne {line} : `#pragma tililix buffer A:B` inconnu".replace(" :", f"{NB}:"), "line {line}: unknown `#pragma`"),
    ("Utilisez `l'option?`", "Use `l'option?`"),
    ("Voir https://example.org/a?b=c;d", "See https://example.org/a?b=c;d"),
    ("À 12:30", "At 12:30"),
    ("a;b;c", "a;b;c"),
    ("<span foreground='red'>Texte</span>", "<span foreground='red'>Text</span>"),
    ("Tom &amp; Jerry", "Tom &amp; Jerry"),
    ("{{littéral}}", "{{literal}}"),
    ("?", "?"),
    ("Panneau {pane_number}: {title}", "Pane {pane_number}: {title}"),
    ("Nouvel onglet\n?", "New tab\n?"),
])
def test_code_tokens_and_already_correct_text_stay_untouched(text, source):
    assert normalise("fr", text, source) == text


def test_only_listed_languages_change():
    assert normalise("de", "Ersetzen?") == "Ersetzen?"
    assert normalise("en_GB", "it's") == "it's"


def test_private_use_characters_disable_the_normaliser():
    text = "Remplacer?"
    assert normalise("fr", text) == text


@given(st.text(alphabet="ab {}:;?!'«»`<>/&  _\n", max_size=40))
def test_normalising_is_idempotent_and_only_touches_spaces_and_apostrophes(text):
    once = normalise("fr", text)
    assert normalise("fr", once) == once
    assert scan(once).names == scan(text).names

    def bare(value):
        return value.replace(" ", "").replace(NB, "").replace(" ", "").replace("’", "'")
    assert bare(once) == bare(text)
