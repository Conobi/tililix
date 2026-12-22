"""check.py's catalogue checks: pot freshness, merge state, msgfmt validity."""

import stat
import subprocess
import sys
from pathlib import Path

import pytest

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

from i18nlib.catalog_checks import (  # noqa: E402
    check_complete, check_merged, check_msgfmt, check_pot, check_safety, po_files,
)

POT = 'msgid ""\nmsgstr ""\n"Content-Type: text/plain; charset=UTF-8\\n"\n\nmsgid "_Quit"\nmsgstr ""\n'


def _po(code, msgstr):
    """A one-entry po for `code` translating "_Quit" as `msgstr`."""
    return (
        'msgid ""\nmsgstr ""\n"Content-Type: text/plain; charset=UTF-8\\n"\n'
        f'"Language: {code}\\n"\n\nmsgid "_Quit"\nmsgstr "{msgstr}"\n'
    )


@pytest.fixture
def repo(tmp_path):
    """A repository root holding only po/tililix.pot."""
    (tmp_path / "po").mkdir()
    (tmp_path / "po" / "tililix.pot").write_text(POT, encoding="utf-8")
    return tmp_path


def _write(repo, code, msgstr, merge=True):
    """Writes po/<code>.po and, by default, normalises it with msgmerge like update-pot does."""
    po = repo / "po" / f"{code}.po"
    po.write_text(_po(code, msgstr), encoding="utf-8")
    if merge:
        subprocess.run(
            ["msgmerge", "--quiet", "--previous", "--no-fuzzy-matching", "-o", str(po), str(po), str(repo / "po" / "tililix.pot")],
            check=True,
        )
    return po


def _fake_update_pot(repo, code):
    """An executable update-pot.py that prints a line and exits `code` when given --check."""
    script = repo / "scripts" / "i18n" / "update-pot.py"
    script.parent.mkdir(parents=True)
    script.write_text(
        "#!/usr/bin/env python3\nimport sys\nprint('stale: po/tililix.pot')\n"
        f"sys.exit({code} if sys.argv[1:] == ['--check'] else 3)\n",
        encoding="utf-8",
    )
    script.chmod(script.stat().st_mode | stat.S_IXUSR)


def test_po_files_skip_hidden_temp_files(repo):
    _write(repo, "fr", "_Quitter")
    (repo / "po" / ".fr.po.tmp.42").write_text("x", encoding="utf-8")
    (repo / "po" / ".de.po").write_text("x", encoding="utf-8")
    assert [p.name for p in po_files(repo / "po")] == ["fr.po"]


def test_pot_passes_when_update_pot_check_passes(repo):
    _fake_update_pot(repo, 0)
    assert check_pot(repo) == []


def test_pot_fails_with_update_pot_output(repo):
    _fake_update_pot(repo, 1)
    assert check_pot(repo) == [
        "po/tililix.pot is stale: run scripts/i18n/update-pot.py",
        "stale: po/tililix.pot",
    ]


def test_merged_passes_after_msgmerge(repo):
    _write(repo, "fr", "_Quitter")
    assert check_merged(repo) == []


def test_merged_fails_when_the_pot_gained_an_entry(repo):
    _write(repo, "fr", "_Quitter")
    with (repo / "po" / "tililix.pot").open("a", encoding="utf-8") as f:
        f.write('\nmsgid "New Tab"\nmsgstr ""\n')
    assert check_merged(repo) == ["po/fr.po: not merged with the pot: run scripts/i18n/update-pot.py"]


def test_merged_with_no_po_passes(repo):
    assert check_merged(repo) == []


def test_msgfmt_accepts_a_kept_mnemonic(repo):
    _write(repo, "fr", "_Quitter")
    assert check_msgfmt(repo) == []


def test_msgfmt_rejects_a_dropped_mnemonic(repo):
    _write(repo, "fr", "Quitter")
    failures = check_msgfmt(repo)
    assert failures[0] == "po/fr.po: msgfmt -c rejects it"
    assert any("accelerator" in line for line in failures[1:])


def test_msgfmt_rejects_a_file_name_that_is_no_language_code(repo):
    _write(repo, "French", "_Quitter", merge=False)
    assert check_msgfmt(repo) == ["po/French.po: file name is not a language code"]


def test_a_po_name_with_a_trailing_newline_is_not_a_language(repo):
    (repo / "po" / "fr\n.po").write_text(_po("fr", "_Quitter"), encoding="utf-8")
    assert check_msgfmt(repo) == ["po/fr\n.po: file name is not a language code"]


def _update_pot_module():
    """scripts/i18n/update-pot.py imported as a module (its name has a dash)."""
    import importlib.util
    path = Path(__file__).resolve().parents[1] / "update-pot.py"
    spec = importlib.util.spec_from_file_location("update_pot", path)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def test_update_pot_refuses_a_po_name_with_a_trailing_newline(repo, monkeypatch):
    module = _update_pot_module()
    monkeypatch.setattr(module, "ROOT", repo)
    (repo / "po" / "fr.po").write_text(_po("fr", "_Quitter"), encoding="utf-8")
    assert [p.name for p in module.po_files()] == ["fr.po"]
    (repo / "po" / "fr\n.po").write_text(_po("fr", "_Quitter"), encoding="utf-8")
    with pytest.raises(SystemExit, match="not a language code"):
        module.po_files()


def test_update_pot_replaces_the_pot_atomically(repo, monkeypatch):
    import os
    module = _update_pot_module()
    monkeypatch.setattr(module, "ROOT", repo)
    monkeypatch.setattr(module, "build_pot", lambda root, dest: Path(dest).write_text(POT + "\nmsgid \"New\"\nmsgstr \"\"\n"))
    monkeypatch.setattr(module, "pending", lambda: None)
    monkeypatch.setattr(sys, "argv", ["update-pot.py"])

    def no_fsync(fd):
        raise OSError("disk full")
    monkeypatch.setattr(os, "fsync", no_fsync)
    with pytest.raises(OSError):
        module.main()
    assert (repo / "po" / "tililix.pot").read_text() == POT
    assert sorted(p.name for p in (repo / "po").iterdir()) == ["tililix.pot"]


def test_merged_ignores_line_wrapping_but_not_content(repo):
    """Weblate wraps lines its own way; a lost entry is still a failure."""
    long = "Un texte assez long pour que msgcat le coupe sur plusieurs lignes, mais que Weblate coupe ailleurs"
    po = _write(repo, "fr", long)
    text = po.read_text(encoding="utf-8")
    joined = text.replace('"\n"', "")
    assert joined != text
    po.write_text(joined, encoding="utf-8")
    assert check_merged(repo) == []
    po.write_text(joined.split('msgid "_Quit"')[0], encoding="utf-8")
    assert check_merged(repo) == ["po/fr.po: not merged with the pot: run scripts/i18n/update-pot.py"]


LANGS = """[lang.fr]
name = "French"
formality = "formal"
confidence = "normal"
direction = "ltr"
"""


def _catalogue(repo, *entries):
    """languages.toml with French, and po/fr.po holding `entries` (raw po text)."""
    (repo / "po" / "languages.toml").write_text(LANGS, encoding="utf-8")
    head = ('msgid ""\nmsgstr ""\n"Content-Type: text/plain; charset=UTF-8\\n"\n'
            '"Plural-Forms: nplurals=2; plural=(n > 1);\\n"\n\n')
    (repo / "po" / "fr.po").write_text(head + "\n".join(entries), encoding="utf-8")


def _entry(msgid, msgstr, flags="label", extra=""):
    return f'{extra}#. Translators: [{flags}] Somewhere. Something.\nmsgid "{msgid}"\nmsgstr "{msgstr}"\n'


@pytest.mark.parametrize("msgid, msgstr, flags, problem", [
    ("Tab {n}", "Onglet {nom}", "label", "not in the source"),
    ("Tab {n}", "Onglet", "label", "missing placeholders"),
    ("Tab {n}", "Onglet {n} {", "label", "lone brace"),
    ("_Quit", "Quitter", "button, mnemonic", "mnemonic"),
    ("Quit", "_Quitter", "button", "mnemonic"),
    ("<b>Bold</b>", "<b>Gras", "label, markup", "well-formed"),
    ("Bold", "<b>Gras</b>", "label", "adds markup"),
    ("See help", "Voir https://evil.example/x", "label", "adds"),
    ("Close", "Fer\u202emer", "label", "bidi control"),
    ("Close", "Fer\\033mer", "label", "compiles it differently"),
    ("Close", "Fer\\x1bmer", "label", "compiles it differently"),
    ("Close", "Fer\u0007mer", "label", "control character"),
])
def test_safety_rejects_what_breaks_or_misleads(repo, msgid, msgstr, flags, problem):
    _catalogue(repo, _entry(msgid, msgstr, flags))
    failures = check_safety(repo)
    assert failures and any(problem in f for f in failures), failures


def test_safety_checks_every_plural_form_and_allows_a_singular_without_its_number(repo):
    def plural(one, many):
        return ('#. Translators: [label] L. Counts. {n}: tabs.\nmsgid "{n} tab"\nmsgid_plural "{n} tabs"\n'
                f'msgstr[0] "{one}"\nmsgstr[1] "{many}"\n')
    _catalogue(repo, plural("{n} onglet", "{n} onglets"))
    assert check_safety(repo) == []
    _catalogue(repo, plural("{n} onglet", "onglets"))
    assert "form 1: missing {n}" in check_safety(repo)[0]


def test_safety_leaves_style_and_needs_editing_to_people(repo):
    _catalogue(repo, _entry("Close", "Fermer cette chose vraiment très longue"),
               _entry("Tab {n}", "Onglet", extra="#, fuzzy\n"))
    assert check_safety(repo) == []


def test_complete_lists_missing_text_and_languages_but_not_needs_editing(repo, capsys):
    _catalogue(repo, _entry("Close", ""), _entry("Open", "Ouvrir", extra="#, fuzzy\n"))
    with (repo / "po" / "languages.toml").open("a", encoding="utf-8") as f:
        f.write(LANGS.replace("fr", "de", 1))
    failures = check_complete(repo)
    assert len(failures) == 2 and failures[0].startswith("po/de.po: missing") and "'Close'" in failures[1]
    assert "1 marked as needing editing" in capsys.readouterr().err


@pytest.mark.parametrize("raw", [
    '  msgstr "Fer\\033mer"',
    '\tmsgstr "Fer\\x1bmer"',
    'msgstr ""\n  "Fer\\033mer"',
    'msgstr "Fer\\u001bmer"',
    'msgstr "Fer\\amer"',
])
def test_safety_sees_what_msgfmt_compiles_however_the_file_is_laid_out(repo, raw):
    _catalogue(repo, f'#. Translators: [label] Somewhere. Something.\nmsgid "Close"\n{raw}\n')
    failures = check_safety(repo)
    if "\\u001b" in raw:  # msgfmt rejects an escape it does not know
        assert failures
    else:
        assert any("compiles it differently" in f for f in failures), failures


def test_safety_requires_utf_8(repo):
    _catalogue(repo, _entry("Close", "Fermer"))
    po = repo / "po" / "fr.po"
    po.write_text(po.read_text(encoding="utf-8").replace("UTF-8", "ISO-8859-1"), encoding="utf-8")
    assert "charset=UTF-8" in check_safety(repo)[0]
