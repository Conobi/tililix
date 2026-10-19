import pytest
from hypothesis import given
from hypothesis import strategies as st

from i18nlib.plural import U64, PluralError, evaluate, parse_expression, parse_plural_forms, sample_slots

# msginit (GNU gettext 1.0) values; the 13 msginit leaves empty come from the
# installed gtk40 catalogues (ar eu gl hi id is ka mr ne oc ta zh_CN zh_TW).
PLURAL_FORMS = {
    "ar": "nplurals=6; plural=n==0 ? 0 : n==1 ? 1 : n==2 ? 2 : n%100>=3 && n%100<=10 ? 3 : n%100>=11 ? 4 : 5;",
    "bg": "nplurals=2; plural=(n != 1);",
    "ca": "nplurals=2; plural=(n != 1);",
    "cs": "nplurals=3; plural=(n==1) ? 0 : (n>=2 && n<=4) ? 1 : 2;",
    "da": "nplurals=2; plural=(n != 1);",
    "de": "nplurals=2; plural=(n != 1);",
    "el": "nplurals=2; plural=(n != 1);",
    "en_GB": "nplurals=2; plural=(n != 1);",
    "eo": "nplurals=2; plural=(n != 1);",
    "es": "nplurals=2; plural=(n != 1);",
    "et": "nplurals=2; plural=(n != 1);",
    "eu": "nplurals=2; plural=(n != 1);",
    "fi": "nplurals=2; plural=(n != 1);",
    "fr": "nplurals=2; plural=(n > 1);",
    "gl": "nplurals=2; plural=(n != 1);",
    "he": "nplurals=2; plural=(n != 1);",
    "hi": "nplurals=2; plural=(n != 1);",
    "hr": "nplurals=3; plural=(n%10==1 && n%100!=11 ? 0 : n%10>=2 && n%10<=4 && (n%100<10 || n%100>=20) ? 1 : 2);",
    "hu": "nplurals=2; plural=(n != 1);",
    "id": "nplurals=1; plural=0;",
    "is": "nplurals=2; plural=n != 1;",
    "it": "nplurals=2; plural=(n != 1);",
    "ja": "nplurals=1; plural=0;",
    "ka": "nplurals=2; plural=(n != 1);",
    "ko": "nplurals=1; plural=0;",
    "lt": "nplurals=3; plural=(n%10==1 && n%100!=11 ? 0 : n%10>=2 && (n%100<10 || n%100>=20) ? 1 : 2);",
    "mr": "nplurals=2; plural=(n!=1);",
    "nb": "nplurals=2; plural=(n != 1);",
    "ne": "nplurals=2;plural=(n!=1);",
    "nl": "nplurals=2; plural=(n != 1);",
    "oc": "nplurals=2; plural=(n > 1);",
    "pl": "nplurals=3; plural=(n==1 ? 0 : n%10>=2 && n%10<=4 && (n%100<10 || n%100>=20) ? 1 : 2);",
    "pt": "nplurals=2; plural=(n != 1);",
    "pt_BR": "nplurals=2; plural=(n > 1);",
    "ro": "nplurals=3; plural=n==1 ? 0 : (n==0 || (n%100 > 0 && n%100 < 20)) ? 1 : 2;",
    "ru": "nplurals=3; plural=(n%10==1 && n%100!=11 ? 0 : n%10>=2 && n%10<=4 && (n%100<10 || n%100>=20) ? 1 : 2);",
    "sr": "nplurals=3; plural=(n%10==1 && n%100!=11 ? 0 : n%10>=2 && n%10<=4 && (n%100<10 || n%100>=20) ? 1 : 2);",
    "sv": "nplurals=2; plural=(n != 1);",
    "ta": "nplurals=2; plural=(n!=1);",
    "tr": "nplurals=2; plural=(n != 1);",
    "uk": "nplurals=3; plural=(n%10==1 && n%100!=11 ? 0 : n%10>=2 && n%10<=4 && (n%100<10 || n%100>=20) ? 1 : 2);",
    "vi": "nplurals=1; plural=0;",
    "zh_CN": "nplurals=1; plural=0;",
    "zh_TW": "nplurals=1; plural=0;",
}


def test_table_covers_the_44_languages():
    assert len(PLURAL_FORMS) == 44


@pytest.mark.parametrize("code", sorted(PLURAL_FORMS))
def test_every_slot_has_samples_that_map_to_it(code):
    forms = parse_plural_forms(PLURAL_FORMS[code])
    slots = sample_slots(forms)
    assert len(slots) == forms.nplurals
    for index, samples in enumerate(slots):
        assert 1 <= len(samples) <= 3
        assert all(forms.slot(n) == index for n in samples)


def test_french_and_arabic_samples():
    assert sample_slots(parse_plural_forms(PLURAL_FORMS["fr"])) == [[0, 1], [2, 3, 4]]
    assert sample_slots(parse_plural_forms(PLURAL_FORMS["ar"])) == [
        [0], [1], [2], [3, 4, 5], [11, 12, 13], [100, 101, 102],
    ]


@pytest.mark.parametrize("header", [
    None, "", "nplurals=2;", "plural=(n != 1);", "nplurals=0; plural=0;",
    "nplurals=2; plural=(n != 1;", "nplurals=2; plural=n ** 2;", "nplurals=2; plural=import os;",
    "nplurals=2; plural=n ? 1;", "nplurals=2; plural=99999999999999999999999;",
])
def test_malformed_headers_are_refused(header):
    with pytest.raises(PluralError):
        parse_plural_forms(header)


def test_division_by_zero_is_an_error_but_short_circuit_skips_it():
    with pytest.raises(PluralError):
        evaluate(parse_expression("n / 0"), 3)
    assert evaluate(parse_expression("0 && n / 0"), 3) == 0
    assert evaluate(parse_expression("n == 1 ? 0 : 1 % (n - n)"), 1) == 0


def test_out_of_range_slot_is_an_error():
    with pytest.raises(PluralError):
        sample_slots(parse_plural_forms("nplurals=2; plural=n;"))


def test_wrapping_u64_subtraction():
    assert evaluate(parse_expression("n - 1"), 0) == U64


# ---- random expressions against an independent reference evaluator ----

PREC = {"?:": 0, "||": 1, "&&": 2, "==": 3, "!=": 3, "<": 4, ">": 4, "<=": 4, ">=": 4,
        "+": 5, "-": 5, "*": 6, "/": 6, "%": 6, "!": 7, "n": 8, "num": 8}

leaves = st.one_of(st.just(("n",)), st.integers(0, 120).map(lambda v: ("num", v)))
exprs = st.recursive(leaves, lambda sub: st.one_of(
    sub.map(lambda a: ("!", a)),
    st.tuples(st.sampled_from(["||", "&&", "==", "!=", "<", ">", "<=", ">=", "+", "-", "*", "/", "%"]), sub, sub),
    st.tuples(st.just("?:"), sub, sub, sub),
), max_leaves=12)


def render(node) -> str:
    """Minimal-parenthesis rendering, so the parser's precedence is exercised."""
    op = node[0]
    if op == "n":
        return "n"
    if op == "num":
        return str(node[1])
    if op == "!":
        inner = render(node[1])
        return f"!{inner}" if PREC[node[1][0]] >= 7 else f"!({inner})"
    if op == "?:":
        cond = render(node[1])
        cond = f"({cond})" if PREC[node[1][0]] == 0 else cond
        return f"{cond} ? {render(node[2])} : {render(node[3])}"
    left, right = render(node[1]), render(node[2])
    if PREC[node[1][0]] < PREC[op]:
        left = f"({left})"
    if PREC[node[2][0]] <= PREC[op]:
        right = f"({right})"
    return f"{left} {op} {right}"


def reference(node, n):
    """An independent evaluator over the generated AST (raises ZeroDivisionError), the oracle for `evaluate`."""
    op = node[0]
    if op == "n":
        return n
    if op == "num":
        return node[1]
    if op == "!":
        return 0 if reference(node[1], n) else 1
    if op == "?:":
        return reference(node[2], n) if reference(node[1], n) else reference(node[3], n)
    if op == "&&":
        return 1 if reference(node[1], n) and reference(node[2], n) else 0
    if op == "||":
        return 1 if reference(node[1], n) or reference(node[2], n) else 0
    a, b = reference(node[1], n), reference(node[2], n)
    if op in "/%" and b == 0:
        raise ZeroDivisionError
    return {
        "+": lambda: (a + b) % 2**64, "-": lambda: (a - b) % 2**64, "*": lambda: (a * b) % 2**64,
        "/": lambda: a // b, "%": lambda: a % b, "<": lambda: int(a < b), ">": lambda: int(a > b),
        "<=": lambda: int(a <= b), ">=": lambda: int(a >= b), "==": lambda: int(a == b), "!=": lambda: int(a != b),
    }[op]()


@given(exprs, st.integers(0, 1_000_000))
def test_parser_matches_reference_evaluator(node, n):
    parsed = parse_expression(render(node))
    try:
        expected = reference(node, n)
    except ZeroDivisionError:
        with pytest.raises(PluralError):
            evaluate(parsed, n)
        return
    assert evaluate(parsed, n) == expected


@pytest.mark.parametrize("expression", [
    "(" * 3000 + "n" + ")" * 3000,
    "!" * 5000 + "n",
    "+".join(["n"] * 20000),
    "1" * 5000,
], ids=["nested-parens", "bangs", "long-sum", "huge-literal"])
def test_hostile_expressions_are_plural_errors(expression):
    with pytest.raises(PluralError):
        parse_plural_forms(f"nplurals=2; plural={expression};")


def test_hostile_nplurals_is_a_plural_error():
    with pytest.raises(PluralError):
        parse_plural_forms(f"nplurals={'2' * 5000}; plural=0;")


def test_a_long_real_expression_still_parses():
    arabic = ("nplurals=6; plural=(n==0 ? 0 : n==1 ? 1 : n==2 ? 2 : n%100>=3 && n%100<=10 ? 3 "
              ": n%100>=11 ? 4 : 5);")
    assert parse_plural_forms(arabic).nplurals == 6
