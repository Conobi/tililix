import json

import pytest
from hypothesis import given
from hypothesis import strategies as st

from i18nlib.plural import parse_plural_forms, sample_slots
from i18nlib.validate import Policy, check_forms, validate_response
from rule_fixtures import PLURALS, RULE_FIXTURES

POLICIES = {
    "fr": Policy("fr", 2, ("Tililix", "GTK"), (("tab", "onglet"),)),
    "ru": Policy("ru", 3, ("Tililix",)),
    "de": Policy("de", 2, ("Tililix",), (("pane", "Bereich"),), strict_glossary=True),
}


@pytest.mark.parametrize("fixture", RULE_FIXTURES, ids=lambda f: f.rule)
def test_every_rule_rejects_its_fixture(fixture):
    errors, _ = check_forms(fixture.entry(), fixture.forms, POLICIES[fixture.lang])
    assert errors, fixture.rule


def test_good_forms_pass_with_warnings_only():
    from rule_fixtures import Fixture, FILES, TAB
    plural = Fixture("ok", "fr", "{n} file", FILES, [], "{n} files", ["rust-format"]).entry()
    assert check_forms(plural, ["{n} fichier", "{n} fichiers"], POLICIES["fr"]) == ([], [])
    tab = Fixture("ok", "fr", "Close tab…", TAB, []).entry()
    errors, warnings = check_forms(tab, ["Fermer l'onglet..."], POLICIES["fr"])
    assert errors == [] and any("ellipsis" in w for w in warnings)
    errors, warnings = check_forms(tab, ["Fermer la page…"], POLICIES["fr"])
    assert errors == [] and any("glossary" in w for w in warnings)


def test_glossary_matches_terms_and_targets_ignoring_case():
    from rule_fixtures import Fixture, TAB
    strict = Policy("fr", 2, ("Tililix",), (("tab", "onglet"), ("profile", "Profil")), strict_glossary=True)
    for msgid, form in (("Tab closed", "Onglet fermé"), ("Close the tab", "Fermer l'ONGLET"),
                        ("New profile", "Nouveau profil")):
        assert check_forms(Fixture("ok", "fr", msgid, TAB, []).entry(), [form], strict) == ([], []), msgid
    errors, _ = check_forms(Fixture("ok", "fr", "New Tab", TAB, []).entry(), ["Nouvelle page"], strict)
    assert errors == ["form 0: glossary: 'tab' should be 'onglet'"]


def test_do_not_translate_stays_case_sensitive():
    from rule_fixtures import Fixture, TAB
    errors, _ = check_forms(Fixture("ok", "fr", "About Tililix", TAB, []).entry(), ["À propos de tililix"],
                            POLICIES["fr"])
    assert any("untranslated" in e for e in errors)


def test_single_sample_slot_may_omit_count():
    from rule_fixtures import Fixture
    entry = Fixture("ar", "fr", "{n} file", "Translators: [label] L. C. {n}: count.", [], "{n} files").entry()
    entry["plural_slots"] = [{"index": 0, "sample_n": [1]}, {"index": 1, "sample_n": [0, 2, 3]}]
    assert check_forms(entry, ["un fichier", "{n} fichiers"], POLICIES["fr"])[0] == []


def test_cjk_mnemonic_suffix_is_accepted():
    from rule_fixtures import Fixture
    entry = Fixture("cjk", "fr", "_Quit", "Translators: [button, mnemonic] Dialog. Quits.", []).entry()
    assert check_forms(entry, ["終了(_Q)"], Policy("ja", 1))[0] == []


def _request(entries, code="fr"):
    """The request fields the validator reads."""
    return {"language": {"code": code}, "entries": entries}


def test_response_level_sorting():
    from rule_fixtures import Fixture, TAB
    a = Fixture("a", "fr", "New Tab", TAB, []).entry()
    b = Fixture("b", "fr", "New Window", "Translators: [button] Bar. Opens a window.", []).entry()
    c = Fixture("c", "fr", "Bad", "Translators: [button] Bar. Bad.", []).entry()
    response = {"schema": "tililix-i18n-response/1", "language": "fr", "translations": [
        {"key": a["key"], "msgstr": ["Nouvel onglet"]},
        {"key": c["key"], "msgstr": [""]},
        {"key": "ffffffffffffffff", "msgstr": ["x"]},
    ]}
    outcome = validate_response(_request([a, b, c]), response, POLICIES["fr"])
    assert outcome.accepted == {a["key"]: ["Nouvel onglet"]}
    assert list(outcome.rejected) == [c["key"]]
    assert outcome.missing == [b["key"]]
    assert outcome.ignored == ["ffffffffffffffff"]


def test_duplicates_are_ignored_and_retried():
    from rule_fixtures import Fixture, TAB
    a = Fixture("a", "fr", "New Tab", TAB, []).entry()
    response = {"schema": "tililix-i18n-response/1", "language": "fr", "translations": [
        {"key": a["key"], "msgstr": ["Nouvel onglet"]}, {"key": a["key"], "msgstr": ["Onglet"]}]}
    outcome = validate_response(_request([a]), response, POLICIES["fr"])
    assert outcome.ignored == [a["key"]] and outcome.missing == [a["key"]] and not outcome.accepted


@pytest.mark.parametrize("response", [
    {"schema": "tililix-i18n-response/1", "language": "de", "translations": []},
    {"schema": "tililix-i18n-response/1", "language": "fr", "translations": [], "note": "hi"},
    "not an object",
])
def test_batch_level_rejections(response):
    assert validate_response(_request([]), response, POLICIES["fr"]).batch_error


# ---- placeholder-set preservation (hypothesis) ----

NAME = st.sampled_from(["a", "b", "app", "n", "x_1"])
TEXT = st.text(alphabet="abc éß ", max_size=4)


def build(tokens):
    """A source string from (kind, value) tokens; `name` tokens become `{value}`."""
    return "".join(f"{{{v}}}" if kind == "name" else v for kind, v in tokens)


tokens = st.lists(st.one_of(NAME.map(lambda v: ("name", v)), TEXT.map(lambda v: ("text", v))), max_size=5)


@given(st.sampled_from(sorted(PLURALS)), tokens, st.booleans(), st.lists(tokens, min_size=1, max_size=3))
def test_accepted_forms_preserve_the_placeholder_set(code, source_tokens, is_plural, form_tokens):
    from rule_fixtures import Fixture
    msgid = build(source_tokens) or "x"
    plural = (msgid + " {n}") if is_plural else None
    used = sorted({v for k, v in source_tokens if k == "name"} | ({"n"} if is_plural else set()))
    note = "Translators: [label] L. P." + "".join(f" {{{n}}}: m." for n in used)
    entry = Fixture("h", code, msgid, note, [], plural).entry()
    policy = Policy(code, parse_plural_forms(PLURALS[code]).nplurals)
    count = 1 if plural is None else policy.nplurals
    forms = [build(form_tokens[i % len(form_tokens)]) or "y" for i in range(count)]
    errors, _ = check_forms(entry, forms, policy)
    if errors:
        return
    allowed = set(used) | {v for k, v in source_tokens if k == "name"}
    slots = sample_slots(parse_plural_forms(PLURALS[code]))
    for index, form_tok in enumerate(form_tokens[i % len(form_tokens)] for i in range(count)):
        names = {v for k, v in form_tok if k == "name"}
        assert names <= allowed
        assert (allowed - {"n"}) <= names if plural else names == allowed
        if plural and "n" not in names:
            assert len(slots[index]) == 1


DNT = ("Tililix", "GTK", "OSC", "GLSL", "Pango")
AR = Policy("ar", 6, DNT, (("pane", "لوحة"), ("tab", "لسان")), direction="rtl")
JA = Policy("ja", 1, DNT, (("split", "分割"), ("tab", "タブ"), ("profile", "プロファイル")))
LABEL = "Translators: [label] Settings › Appearance. Names the option."
KEYWORDS = "Translators: [desktop, semicolon-list] Desktop file › Keywords. Search words."
APP_NOTE = "Translators: [dialog-heading] Paste dialog. Asks first. {app}: program name."


def _check(policy, msgid, form, note=LABEL):
    from rule_fixtures import Fixture
    flags = ["rust-format"] if "{" in msgid else []
    return check_forms(Fixture("t", policy.code, msgid, note, [], flags=flags).entry(), [form], policy)


@pytest.mark.parametrize("policy, msgid, form", [
    (JA, "Split Right", "右に分割"), (JA, "New Tab", "新しいタブ"), (JA, "A profile needs a name.", "プロファイルには名前が必要です。"),
    (AR, "Close Pane", "أغلق اللوحة"), (AR, "Close Tab", "إغلاق اللسان"),
    (POLICIES["fr"], "Close Tabs", "Fermer les onglets"),
])
def test_glossary_matches_unspaced_scripts_clitics_and_plurals(policy, msgid, form):
    assert _check(policy, msgid, form) == ([], [])


def test_glossary_source_side_accepts_american_spelling():
    policy = Policy("fr", 2, DNT, (("colour scheme", "thème de couleurs"),))
    _, warnings = _check(policy, "Color Scheme", "Palette")
    assert warnings == ["form 0: glossary: 'colour scheme' should be 'thème de couleurs'"]


@pytest.mark.parametrize("policy, msgid, form", [
    (AR, "Ogg Vorbis or WAV", "Ogg Vorbis أو WAV"),
    (JA, "Ogg Vorbis or WAV", "Ogg Vorbis または WAV"),
    (JA, "FIFO", "FIFO"),
    (JA, "{family} · {size}pt", "{family} · {size}pt"),
    (JA, "config.toml is not valid TOML ({detail})", "config.toml は有効な TOML ではありません ({detail})"),
    (AR, "line {line}: unknown #pragma tililix `{word}`", "السطر {line}: ‏#pragma tililix غير معروف `{word}`"),
])
def test_script_check_ignores_tokens_copied_from_the_source(policy, msgid, form):
    errors, _ = _check(policy, msgid, form)
    assert errors == []


def test_script_check_skips_keyword_lists():
    errors, _ = _check(AR, "terminal;shell;prompt;", "terminal;shell;prompt;طرفية;صدفة;", KEYWORDS)
    assert errors == []


@pytest.mark.parametrize("msgid, form, leaked", [
    ("A tiling terminal emulator for Linux", "محاكي طرفية mosaic لنظام Linux", ["mosaic"]),
    ("Alternative glyph styles this font offers.", "أنماط forms بديله offersها هذا الخط.", ["forms", "offers"]),
    ("{file}: needs float buffers, which this display's OpenGL ES does not offer",
     "{file}: يحتاج إلى مخازن عائمة، which لا يوفره OpenGL ES لهذا العرض", ["which"]),
])
def test_non_latin_translation_rejects_english_leaks(msgid, form, leaked):
    errors, _ = _check(AR, msgid, form)
    assert errors == [f"form 0: Latin-script words that are not names or code from the source: {leaked}"]


@pytest.mark.parametrize("msgid, form, runs", [
    ("Tint the pane header and mark its tab.", "تلوين ترويسة اللوحة并 وضع علامة على لسانها.", ["并"]),
    ("The settings can't store this path: it is too long or has control characters",
     "لا يمكن للإعدادات حفظ هذا المسار: он طويل جدًا أو يحتوي على أحرف تحكم", ["он"]),
])
def test_non_latin_translation_rejects_letters_of_a_third_script(msgid, form, runs):
    errors, _ = _check(AR, msgid, form)
    assert errors == [f"form 0: letters from another script: {runs}"]


@pytest.mark.parametrize("msgid, form", [
    ("Tililix First", "Tililix優先"), ("About Tililix", "Tililixについて"), ("GLSL shaders", "GLSLシェーダー"),
    ("Where notifications appear inside a Tililix window", "Tililixウィンドウ内で通知が表示される場所"),
    ("line {line}: a Tililix shader cannot define mainImage", "{line}行目: TililixシェーダーはmainImageを定義できません"),
    ("a Tililix shader needs background(), moveLetter(), warp(), cursor() or front()",
     "Tililixシェーダーにはbackground()、moveLetter()、warp()、cursor()、front()のいずれかが必要です"),
])
def test_japanese_keeps_protected_names_glued_to_kana_and_kanji(msgid, form):
    assert _check(JA, msgid, form)[0] == []


@pytest.mark.parametrize("msgid, form", [
    ("Color themes, one .toml file each.", "カラーテーマはそれぞれ1つの.tomlファイルです。"),
    ("line {line}: expected #pragma tililix image NAME size WxH format r8|rgba8|indexed, or image NAME palette|data …",
     "行 {line}: 期待されるのは #pragma tililix image NAME size WxH format r8|rgba8|indexed、または image NAME "
     "palette|data … です"),
])
def test_japanese_accepts_code_and_syntax_copied_from_the_source(msgid, form):
    assert _check(JA, msgid, form)[0] == []


def test_keyword_lists_still_reject_a_third_script():
    errors, _ = _check(AR, "terminal;shell;", "terminal;shell;طرفية;终端;", KEYWORDS)
    assert errors == ["form 0: letters from another script: ['终端']"]


@pytest.mark.parametrize("policy, form, error", [
    (AR, "طرفية؛صدفة؛موجه؛أمر؛سطر الأوامر؛بلاطات؛terminal;shell;prompt;command;commandline;tiling;",
     "form 0: keywords must be separated by ASCII ';' only, not ['؛']"),
    (JA, "端末；シェル；terminal;", "form 0: keywords must be separated by ASCII ';' only, not ['；']"),
    (JA, "端末、シェル;terminal;", "form 0: keywords must be separated by ASCII ';' only, not ['、']"),
    (AR, "طرفية،صدفة;terminal;", "form 0: keywords must be separated by ASCII ';' only, not ['،']"),
    (POLICIES["fr"], "terminal;Terminal;console;", "form 0: duplicate keywords ['terminal']"),
])
def test_keyword_lists_need_ascii_semicolons_and_distinct_items(policy, form, error):
    errors, _ = _check(policy, "terminal;shell;prompt;command;commandline;tiling;", form, KEYWORDS)
    assert errors == [error]


def test_length_ratio_warns_only_from_fifteen_source_chars():
    assert _check(POLICIES["fr"], "Lime", "Vert citron")[1] == []
    _, warnings = _check(POLICIES["fr"], "Show the bell", "Afficher l’indicateur visuel du bip")
    assert warnings == []
    _, warnings = _check(POLICIES["fr"], "Reset the zoom.", "Rétablir le niveau d’agrandissement par défaut.")
    assert warnings == ["form 0: 47/15 chars over ratio 2.0"]


def test_length_error_says_how_much_to_shorten():
    errors, _ = _check(POLICIES["fr"], "Custom color", "Couleur personnalisée",
                       "Translators: [label] Colour menu. Names the item. Max 20 chars.")
    assert errors == ["form 0: 21 chars, note allows at most 20: shorten by at least 1"]


def test_french_answers_are_typeset_before_checks_and_merge():
    from rule_fixtures import Fixture
    paste = Fixture("p", "fr", "Paste for {app}?", APP_NOTE, [], flags=["rust-format"]).entry()
    keys = Fixture("k", "fr", "terminal;shell;", KEYWORDS, []).entry()
    response = {"schema": "tililix-i18n-response/1", "language": "fr", "translations": [
        {"key": paste["key"], "msgstr": ["Coller pour {app}?"]},
        {"key": keys["key"], "msgstr": ["terminal;shell;console;"]}]}
    outcome = validate_response(_request([paste, keys]), response, POLICIES["fr"])
    assert outcome.accepted == {paste["key"]: ["Coller pour {app} ?"], keys["key"]: ["terminal;shell;console;"]}


def test_typesetting_counts_towards_the_length_limit():
    errors, _ = _check(POLICIES["fr"], "Quit?", "Quitter?", "Translators: [button] Dialog. Quits. Max 8 chars.")
    assert errors == []
    from rule_fixtures import Fixture
    entry = Fixture("q", "fr", "Quit?", "Translators: [button] Dialog. Quits. Max 8 chars.", []).entry()
    response = {"schema": "tililix-i18n-response/1", "language": "fr",
                "translations": [{"key": entry["key"], "msgstr": ["Quitter?"]}]}
    outcome = validate_response(_request([entry]), response, POLICIES["fr"])
    assert outcome.rejected[entry["key"]] == ["form 0: 9 chars, note allows at most 8: shorten by at least 1"]


def test_a_broken_no_break_space_escape_is_rejected_with_a_fixable_reason():
    from rule_fixtures import Fixture
    entry = Fixture("nul", "fr", "Adds the ones that are missing. Edited files are kept; the default comes beside them.",
                    "Translators: [row-subtitle] Preferences › Themes. Explains the button.", []).entry()
    answer = "Ajoute ceux qui manquent. Les fichiers modifiés sont gardés\u0000a0 ; le défaut est ajouté à côté."
    response = {"schema": "tililix-i18n-response/1", "language": "fr",
                "translations": [{"key": entry["key"], "msgstr": [answer]}]}
    outcome = validate_response(_request([entry]), response, POLICIES["fr"])
    assert outcome.rejected[entry["key"]] == [
        "form 0: control character U+0000: remove it and write every character as itself, never as an escape "
        "sequence (a plain space where a no-break space was meant)"]


def _answer(entry, forms, code):
    """A one-entry response for `entry`."""
    return {"schema": "tililix-i18n-response/1", "language": code,
            "translations": [{"key": entry["key"], "msgstr": forms}]}


def test_direction_marks_follow_the_language_direction():
    from rule_fixtures import Fixture
    entry = Fixture("rlm", "ar", "line {line}: #version is set by Tililix",
                    "Translators: [label] Shader errors. Names the failing line. {line}: a line number, e.g. `3`.", []).entry()
    form = "السطر {line}: يُعيّن Tililix‏ #version"
    rtl = Policy("ar", 6, ("Tililix",), direction="rtl")
    assert validate_response(_request([entry], "ar"), _answer(entry, [form], "ar"), rtl).accepted
    ltr = Policy("ar", 6, ("Tililix",))
    outcome = validate_response(_request([entry], "ar"), _answer(entry, [form], "ar"), ltr)
    assert any("U+200F" in reason for reason in outcome.rejected[entry["key"]])


def test_a_lone_surrogate_from_the_model_is_rejected_not_merged():
    from rule_fixtures import Fixture, TAB
    entry = Fixture("cs", "fr", "New Tab", TAB, []).entry()
    response = json.loads('{"schema": "tililix-i18n-response/1", "language": "fr", "translations": '
                          f'[{{"key": "{entry["key"]}", "msgstr": ["Nouvel onglet \\ud800"]}}]}}')
    outcome = validate_response(_request([entry]), response, POLICIES["fr"])
    assert not outcome.accepted
    assert any("lone surrogate U+D800" in reason for reason in outcome.rejected[entry["key"]])


def test_the_language_policy_carries_the_direction():
    import translate
    from i18nlib.languages import parse_languages
    from i18nlib.plural import parse_plural_forms
    langs = parse_languages({"lang": {"ar": {"name": "Arabic", "formality": "formal", "confidence": "normal",
                                             "direction": "rtl"}}})
    plural = parse_plural_forms("nplurals=1; plural=0;")
    assert translate.language_policy(langs, langs.langs["ar"], plural).direction == "rtl"
