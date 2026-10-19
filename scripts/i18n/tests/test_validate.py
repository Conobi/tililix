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
