import pytest

from i18nlib.textrules import (
    control_problems, grapheme_len, has_word, markup_hints, mnemonic_count, remove_words,
    script_share, unsafe_tokens,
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


def test_has_word_ignoring_case_casefolds_and_stays_whole_word():
    assert has_word("Onglet fermé", "onglet", ignore_case=True)
    assert has_word("Close the Tab", "tab", ignore_case=True)
    assert has_word("STRASSE", "Straße", ignore_case=True)
    assert not has_word("Onglets fermés", "onglet", ignore_case=True)


def test_script_share():
    assert script_share("fr", "Bonjour") is None
    assert script_share("ru", "123 !") is None
    assert script_share("ru", "Открыть вкладку") == 1.0
    assert script_share("ru", "Open the tab") == 0.0
    assert script_share("ja", "タブを開く") == 1.0
    assert script_share("zh_CN", "打开标签页") == 1.0
