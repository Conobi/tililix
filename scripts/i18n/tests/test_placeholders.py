from hypothesis import given
from hypothesis import strategies as st

from i18nlib.placeholders import escape, names_of, scan, strip_placeholders

NAMES = st.from_regex(r"[A-Za-z_][A-Za-z0-9_]{0,6}", fullmatch=True)
LITERAL = st.text(alphabet=st.characters(blacklist_characters="{}", codec="utf-8"), max_size=6)
STRAY = st.sampled_from(["{", "}", "{}", "{0}", "{n:>3}", "{ x}"])


def test_names_escapes_and_stray():
    result = scan("{{a}} {b} {0} {} } {c}{c} {n:>3}")
    assert result.names == ("b", "c", "c")
    assert result.stray == ("{0}", "{}", "}", "{n:>3}")


def test_brace_inside_stray_span_is_rescanned():
    assert scan("{a {b}").names == ("b",)
    assert scan("{a {b}").stray == ("{",)


def test_names_of_unions_and_skips_none():
    assert names_of("{a} {b}", None, "{n}") == {"a", "b", "n"}


def test_strip_placeholders_keeps_prose():
    assert strip_placeholders("Copy {n} items {{x}}") == "Copy   items x"


@given(st.text(max_size=40))
def test_escape_round_trip_has_no_tokens(text):
    assert scan(escape(text)) == scan("")


@given(st.lists(st.one_of(
    NAMES.map(lambda n: ("name", n)),
    LITERAL.map(lambda t: ("lit", t)),
    STRAY.map(lambda s: ("stray", s)),
    st.sampled_from([("lit", "{{"), ("lit", "}}")]),
), max_size=8))
def test_scan_recovers_generated_tokens(tokens):
    # A space between tokens keeps them from merging into other tokens.
    text = " ".join(f"{{{v}}}" if k == "name" else v for k, v in tokens)
    result = scan(text)
    assert result.names == tuple(v for k, v in tokens if k == "name")
    assert bool(result.stray) == any(k == "stray" for k, _ in tokens)
