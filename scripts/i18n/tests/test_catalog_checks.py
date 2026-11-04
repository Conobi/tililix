"""check.py's catalogue checks: pot freshness, merge state, msgfmt validity."""

import stat
import subprocess
import sys
from pathlib import Path

import pytest

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

from i18nlib.catalog_checks import check_merged, check_msgfmt, check_pot, po_files  # noqa: E402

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
    monkeypatch.setattr(module, "build_pot", lambda dest: Path(dest).write_text(POT + "\nmsgid \"New\"\nmsgstr \"\"\n"))
    monkeypatch.setattr(sys, "argv", ["update-pot.py"])

    def no_fsync(fd):
        raise OSError("disk full")
    monkeypatch.setattr(os, "fsync", no_fsync)
    with pytest.raises(OSError):
        module.main()
    assert (repo / "po" / "tililix.pot").read_text() == POT
    assert sorted(p.name for p in (repo / "po").iterdir()) == ["tililix.pot"]
