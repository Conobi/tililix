import pytest

from i18nlib.textrules import (
    control_problems, foreign_words, grapheme_len, has_term, has_word, markup_hints, mnemonic_count,
    remove_words, script_share, source_has_term, unsafe_tokens,
)


@pytest.mark.parametrize("text, count", [
    ("_Quit", 1), ("Q_uit", 1), ("snake__case", 0), ("終了(_Q)", 1), ("_A _B", 2), ("trailing_", 0),
    ("Terminal {pane_number}", 0), ("_Open {file_name}", 1),
])
def test_mnemonic_count(text, count):
    assert mnemonic_count(text) == count


def test_markup_hints():
    assert markup_hints("a <b>x</b> &amp; < 3") == {"<b": 1, "</": 1, "&amp;": 1}
    assert not markup_hints("1 < 2 & 3")


@pytest.mark.parametrize("text", [
    "see https://evil.example", "go to evil.com now", "mail me@evil.org", "run $(id)", "use `id`",
    "type sudo rm", "curl it", "sh -c x", "open /etc/passwd", "open ~/x", "scheme ://",
])
def test_unsafe_tokens_found(text):
    assert unsafe_tokens(text)


@pytest.mark.parametrize("text", [
    "Ouvrir un onglet", "z.B. Fenster", "p.ej. ventana", "1/2 écran", "Entrée / Sortie", "e.g. this",
    "Fichier…", "{percent} %",
])
def test_ordinary_prose_is_clean(text):
    assert not unsafe_tokens(text)


def test_control_problems():
    assert control_problems("a\nb", "x\ny") == []
    assert control_problems("ab", "x\ny")
    assert control_problems("a\x07", "a")
    assert control_problems("a‮b", "ab")
    assert control_problems("a‏b‍b", "ab") == []  # RLM and ZWJ allowed
    assert control_problems("a\x85", "a")  # C1


def test_grapheme_len():
    assert grapheme_len("été") == 3
    assert grapheme_len("👩‍💻") == 1
    assert grapheme_len("की") == 1
    assert grapheme_len("abc") == 3


def test_has_word_is_case_sensitive_and_whole_word():
    assert has_word("Close the tab", "tab")
    assert not has_word("Close the tabs", "tab")
    assert not has_word("Close the Tab", "tab")
    assert has_word("Ouvrir Tililix.", "Tililix")
    assert remove_words("GTK et GTKx", ["GTK"]) == "  et GTKx"


@pytest.mark.parametrize("text, term", [
    ("Onglet fermé", "onglet"), ("Fermer l'ONGLET", "onglet"), ("STRASSE", "Straße"),
    ("Fermer les onglets", "onglet"), ("Deux panneaux", "panneau"), ("Fenêtres ouvertes", "fenêtre"),
    ("Les thèmes de couleurs", "thème de couleurs"), ("Copier dans le presse-papiers", "presse-papiers"),
    ("La couleur d’accentuation", "couleur d'accentuation"), ("Bereichen schließen", "Bereich"),
    ("Закрыть вкладку", "вкладка"),
    ("新しいタブ", "タブ"), ("右に分割", "分割"), ("새 탭", "탭"),
    ("إغلاق اللوحة", "لوحة"), ("باللوحة", "لوحة"), ("لوحات", "لوحة"), ("لوحتك", "لوحة"),
    ("مُظلِّل جديد", "مظلل"), ("לשונית חדשה", "לשונית"), ("בלשונית", "לשונית"),
])
def test_has_term_matches_inflected_and_unspaced_forms(text, term):
    assert has_term(text, term)


@pytest.mark.parametrize("text, term", [
    ("Fermer la page", "onglet"), ("Réongleter", "onglet"), ("Un panorama", "panneau"),
    ("Les thèmes de police", "thème de couleurs"), ("新しいウィンドウ", "タブ"), ("لسان جديد", "لوحة"),
    ("Ongletterieaux", "onglet"),
])
def test_has_term_rejects_other_words(text, term):
    assert not has_term(text, term)


@pytest.mark.parametrize("source, term, found", [
    ("Close the Tab", "tab", True), ("Close Tabs", "tab", True), ("Open the table", "tab", False),
    ("Colour Scheme", "colour scheme", True), ("Color scheme", "colour scheme", True),
    ("Pick a colour", "color", True), ("Context Color", "context colour", True),
    ("Grey", "gray", True), ("Splits", "split", True), ("Splitting", "split", False),
    ("Your tab", "our", False),
])
def test_source_has_term_accepts_plurals_and_british_spelling(source, term, found):
    assert source_has_term(source, term) is found


@pytest.mark.parametrize("code, form, allowed, words", [
    ("ar", "أنماط forms بديله offersها هذا الخط.", {"alternative", "glyph"}, ["forms", "offers"]),
    ("ar", "محاكي طرفية mosaic لنظام Linux", {"linux", "a", "tiling"}, ["mosaic"]),
    ("ar", "ملف config.toml ليس بصيغة TOML صالحة", {"config", "toml"}, []),
    ("ja", "終了(_Q)", set(), []),
    ("ja", "TOMLとして読めません", {"toml"}, []), ("ko", "TOML을 읽을 수 없습니다", {"toml"}, []),
    ("ru", "Открытьtab", {"tab"}, ["tab"]),
    ("ja", "Ogg Vorbis または WAV", {"ogg", "vorbis", "or", "wav"}, []),
    ("fr", "Fermer forms", set(), []),
])
def test_foreign_words_lists_latin_words_not_allowed(code, form, allowed, words):
    assert foreign_words(code, form, allowed) == words


def test_script_share():
    assert script_share("fr", "Bonjour") is None
    assert script_share("ru", "123 !") is None
    assert script_share("ru", "Открыть вкладку") == 1.0
    assert script_share("ru", "Open the tab") == 0.0
    assert script_share("ja", "タブを開く") == 1.0
    assert script_share("zh_CN", "打开标签页") == 1.0
