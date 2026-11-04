"""Packaging: catalogues from the po glob, en identity, translated desktop file."""

import sys
from pathlib import Path

import pytest

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

from i18nlib.build_mo import BuildError, build_desktop, compile_catalogues, languages, translates_comment  # noqa: E402

ROOT = Path(__file__).resolve().parents[3]
EN_IDENTITY = ROOT / "scripts" / "i18n" / "en-identity.sh"
COMMENT = "A tiling terminal emulator"
TEMPLATE = (
    "[Desktop Entry]\nType=Application\nName=Tililix\n"
    f"Comment={COMMENT}\nExec=tililix\n"
)
HEADER = 'msgid ""\nmsgstr ""\n"Content-Type: text/plain; charset=UTF-8\\n"\n'
POT = HEADER + f'\n#: data/t.desktop:4\nmsgid "{COMMENT}"\nmsgstr ""\n'


def _po(code, msgstr, fuzzy=False):
    flag = "#, fuzzy\n" if fuzzy else ""
    return HEADER + f'"Language: {code}\\n"\n\n{flag}msgid "{COMMENT}"\nmsgstr "{msgstr}"\n'


@pytest.fixture
def tree(tmp_path):
    """po/ with fr and de, a pot and a desktop template."""
    po = tmp_path / "po"
    po.mkdir()
    (po / "tililix.pot").write_text(POT, encoding="utf-8")
    (po / "fr.po").write_text(_po("fr", "Un émulateur de terminal en mosaïque"), encoding="utf-8")
    (po / "de.po").write_text(_po("de", "Ein kachelnder Terminal-Emulator"), encoding="utf-8")
    (tmp_path / "t.desktop").write_text(TEMPLATE, encoding="utf-8")
    return tmp_path


def test_languages_come_from_the_po_glob(tree):
    (tree / "po" / ".fr.po.tmp.7").write_text("x", encoding="utf-8")
    assert languages(tree / "po") == ["de", "fr"]


def test_a_po_name_that_is_no_language_code_fails(tree):
    (tree / "po" / "French.po").write_text(_po("fr", "x"), encoding="utf-8")
    with pytest.raises(BuildError, match="French.po: not a language code"):
        languages(tree / "po")


def test_every_po_and_the_en_identity_are_compiled(tree):
    dest = tree / "locale"
    assert compile_catalogues(tree / "po", tree / "po" / "tililix.pot", EN_IDENTITY, dest) == ["de", "fr"]
    for code in ("de", "fr", "en"):
        assert (dest / code / "LC_MESSAGES" / "tililix.mo").is_file(), code
    assert not list(dest.rglob(".tililix.mo.tmp.*"))


def test_a_po_msgfmt_rejects_fails_hard(tree):
    (tree / "po" / "fr.po").write_text(HEADER + '\nmsgid "x"\nmsgstr "unterminated\n', encoding="utf-8")
    with pytest.raises(BuildError, match="fr.po"):
        compile_catalogues(tree / "po", tree / "po" / "tililix.pot", EN_IDENTITY, tree / "locale")


def test_desktop_file_carries_every_language(tree):
    out = tree / "out.desktop"
    build_desktop(tree / "po", tree / "t.desktop", out)
    text = out.read_text(encoding="utf-8")
    assert "Comment[fr]=Un émulateur de terminal en mosaïque\n" in text
    assert "Comment[de]=Ein kachelnder Terminal-Emulator\n" in text


def test_a_new_po_ships_with_no_other_edit(tree):
    (tree / "po" / "es.po").write_text(_po("es", "Un emulador de terminal en mosaico"), encoding="utf-8")
    out = tree / "out.desktop"
    build_desktop(tree / "po", tree / "t.desktop", out)
    assert "Comment[es]=Un emulador de terminal en mosaico\n" in out.read_text(encoding="utf-8")
    compile_catalogues(tree / "po", tree / "po" / "tililix.pot", EN_IDENTITY, tree / "locale")
    assert (tree / "locale" / "es" / "LC_MESSAGES" / "tililix.mo").is_file()


def test_translates_comment_ignores_fuzzy_and_empty(tree):
    po = tree / "po"
    assert translates_comment(po, ["de", "fr"], tree / "t.desktop")
    (po / "fr.po").write_text(_po("fr", "Un émulateur", fuzzy=True), encoding="utf-8")
    (po / "de.po").write_text(_po("de", ""), encoding="utf-8")
    assert not translates_comment(po, ["de", "fr"], tree / "t.desktop")


def test_a_po_name_with_a_trailing_newline_is_not_a_language(tree):
    (tree / "po" / "fr\n.po").write_text(_po("fr", "x"), encoding="utf-8")
    with pytest.raises(BuildError, match="not a language code"):
        languages(tree / "po")


def test_compiling_checks_accelerators_like_check_py(tree, tmp_path):
    (tree / "po" / "fr.po").write_text(HEADER + '"Language: fr\\n"\n\nmsgid "_Quit"\nmsgstr "Quitter"\n',
                                       encoding="utf-8")
    with pytest.raises(BuildError, match="accelerator"):
        compile_catalogues(tree / "po", tree / "po" / "tililix.pot", EN_IDENTITY, tmp_path / "out")


@pytest.fixture
def strict_umask():
    """A 077 umask for the test, restored afterwards."""
    import os
    old = os.umask(0o077)
    yield
    os.umask(old)


def test_packaged_files_are_world_readable_whatever_the_umask(tree, strict_umask):
    dest = tree / "locale"
    compile_catalogues(tree / "po", tree / "po" / "tililix.pot", EN_IDENTITY, dest)
    for code in ("de", "fr", "en"):
        assert (dest / code / "LC_MESSAGES" / "tililix.mo").stat().st_mode & 0o777 == 0o644, code
    out = tree / "out.desktop"
    build_desktop(tree / "po", tree / "t.desktop", out)
    assert out.stat().st_mode & 0o777 == 0o644
