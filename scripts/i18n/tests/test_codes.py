import pytest

from i18nlib.codes import CodeError, checked_code


@pytest.mark.parametrize("code", ["fr", "pt_BR", "zh_TW", "sr@latin", "eo", "ast"])
def test_valid_codes_pass_through(code):
    assert checked_code(code) == code


@pytest.mark.parametrize(
    "code", ["", "FR", "fr_br", "../fr", "fr/..", "fr\n", "fr.po", "pt-BR", "abcd", "fr_BR_X", None]
)
def test_malformed_codes_are_refused(code):
    with pytest.raises(CodeError):
        checked_code(code)
