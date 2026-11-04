import tomllib

import pytest

from i18nlib.languages import GLOSSARY_TERMS, LanguagesError, parse_languages

SPEC_EXAMPLE = """
[defaults]
reference_domains = ["gtk40", "libadwaita", "vte-2.91", "nautilus", "gnome-terminal", "ptyxis"]
max_length_ratio = 2.0
do_not_translate = ["Tililix", "GTK", "OSC", "GLSL", "Pango"]

[lang.fr]
name = "French"
formality = "formal"
confidence = "normal"
direction = "ltr"
plural_forms = ""
max_length_ratio = 2.0
strict_glossary = false
notes = "Narrow no-break space before : ; ? ! and inside « »."
[lang.fr.glossary]
pane = "panneau"
tab = "onglet"
"""


def test_spec_example_parses():
    langs = parse_languages(tomllib.loads(SPEC_EXAMPLE))
    fr = langs.langs["fr"]
    assert (fr.name, fr.formality, fr.direction, fr.strict_glossary) == ("French", "formal", "ltr", False)
    assert fr.glossary == (("pane", "panneau"), ("tab", "onglet"))
    assert langs.do_not_translate[0] == "Tililix"
    assert langs.may_keep == ()


def test_may_keep_names_parse_apart_from_do_not_translate():
    langs = parse_languages(tomllib.loads('[defaults]\ndo_not_translate = ["Nerd"]\nmay_keep = ["Retina"]\n'))
    assert (langs.do_not_translate, langs.may_keep) == (("Nerd",), ("Retina",))


def test_defaults_fill_optional_keys():
    data = tomllib.loads('[defaults]\nmax_length_ratio = 3\n[lang.de]\nname="German"\nformality="formal"\n'
                        'confidence="low"\ndirection="ltr"\n')
    de = parse_languages(data).langs["de"]
    assert (de.max_length_ratio, de.plural_forms, de.notes, de.glossary) == (3.0, "", "", ())


@pytest.mark.parametrize("text, needle", [
    ('[lang.fr]\nname="F"\nformality="formal"\nconfidence="normal"', "missing"),
    ('[lang.fr]\nname="F"\nformality="polite"\nconfidence="normal"\ndirection="ltr"', "formality"),
    ('[lang.fr]\nname="F"\nformality="formal"\nconfidence="normal"\ndirection="ltr"\ncolour="x"', "unknown"),
    ('[lang."../x"]\nname="F"\nformality="formal"\nconfidence="normal"\ndirection="ltr"', "invalid language code"),
    ('[defaults]\nfoo = 1', "unknown keys"),
    ('[defaults]\nmay_keep = "Retina"', "may_keep: expected list"),
    ('[defaults]\nmay_keep = [1]', "may_keep\\[\\]: expected str"),
    ('[defaults]\nmax_length_ratio = 0', "positive"),
    ('[lang.fr]\nname="F"\nformality="formal"\nconfidence="normal"\ndirection="ltr"\nstrict_glossary=1', "bool"),
    ("extra = 1", "top-level"),
    ('[defaults]\nreference_domains = ["../../etc/x"]', "reference domain"),
    ('[defaults]\nreference_domains = ["gtk40/x"]', "reference domain"),
    ('[defaults]\nreference_domains = ["gtk..40"]', "reference domain"),
    ('[defaults]\nreference_domains = [""]', "reference domain"),
])
def test_malformed_files_are_refused(text, needle):
    with pytest.raises(LanguagesError, match=needle):
        parse_languages(tomllib.loads(text))


def test_duplicate_glossary_keys_are_refused_by_toml():
    with pytest.raises(tomllib.TOMLDecodeError):
        tomllib.loads('[lang.fr.glossary]\npane = "a"\npane = "b"\n')


def test_sixteen_glossary_terms():
    assert len(GLOSSARY_TERMS) == 16
