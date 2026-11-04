import fcntl
import os
import subprocess
import sys
import textwrap

import pytest

from i18nlib.locks import language_lock
from i18nlib.pofile import ToolError, commit_po, load_po, new_po, remove_stale_temps, render_po, temp_path

POT = textwrap.dedent('''\
    msgid ""
    msgstr ""
    "Project-Id-Version: tililix\\n"
    "MIME-Version: 1.0\\n"
    "Content-Type: text/plain; charset=UTF-8\\n"
    "Content-Transfer-Encoding: 8bit\\n"

    #. Translators: [button] Header bar. Opens a new tab with a long purpose so that the comment line is wrapped.
    #: crates/tililix-gtk/src/window.rs:240
    msgid "New Tab"
    msgstr ""

    #. Translators: [label] List. Counts. {n}: count.
    #: a.rs:1
    #, rust-format
    msgid "{n} file"
    msgid_plural "{n} files"
    msgstr[0] ""
    msgstr[1] ""
''')


@pytest.fixture
def po_dir(tmp_path):
    """A po/ directory holding the test pot and a committed, untranslated fr.po."""
    (tmp_path / "po").mkdir()
    (tmp_path / "po" / "tililix.pot").write_text(POT, encoding="utf-8")
    po = new_po(tmp_path / "po" / "tililix.pot", "fr", "")
    commit_po(po, tmp_path / "po" / "fr.po")
    return tmp_path / "po"


def _translate(po):
    """Fill two entries, one long enough that gettext wraps it."""
    po.find("New Tab").msgstr = "Nouvel onglet avec un texte assez long pour que gettext le replie sur deux lignes"
    po.find("{n} file").msgstr_plural = {0: "{n} fichier", 1: "{n} fichiers"}


def test_commit_matches_gettext_layout(po_dir):
    path = po_dir / "fr.po"
    po = load_po(path)
    _translate(po)
    commit_po(po, path)
    text = path.read_bytes()
    assert not text.startswith(b"#\n")
    merged = po_dir / "merged.po"
    subprocess.run(["msgmerge", "--quiet", "--previous", "--no-fuzzy-matching", "-o", str(merged), str(path),
                    str(po_dir / "tililix.pot")], check=True)
    assert merged.read_bytes() == text
    assert not list(po_dir.glob(".fr.po.tmp.*"))


def test_new_po_applies_plural_override(po_dir):
    po = new_po(po_dir / "tililix.pot", "ja", "nplurals=1; plural=0;")
    assert po.metadata["Plural-Forms"] == "nplurals=1; plural=0;"
    assert po.metadata["Language"] == "ja"


def test_new_english_po_starts_untranslated(po_dir):
    """msginit copies every msgid for English locales; en_GB still needs its own spelling pass."""
    po = new_po(po_dir / "tililix.pot", "en_GB", "")
    assert po.find("New Tab").msgstr == ""
    assert po.find("{n} file").msgstr_plural == {0: "", 1: ""}
    assert po.metadata["Language"] == "en_GB"


@pytest.mark.parametrize("step", ["write", "msgcat", "fsync", "msgfmt", "replace"])
def test_failure_at_any_step_keeps_the_old_file(po_dir, step):
    path = po_dir / "fr.po"
    before = path.read_bytes()
    po = load_po(path)
    _translate(po)

    def hook(current):
        if current == step:
            raise OSError(f"injected at {step}")

    with pytest.raises(OSError):
        commit_po(po, path, hook)
    assert path.read_bytes() == before
    assert not temp_path(path).exists()


def test_msgfmt_rejection_keeps_the_old_file(po_dir):
    path = po_dir / "fr.po"
    before = path.read_bytes()
    po = load_po(path)
    po.find("{n} file").msgstr_plural = {0: "{n} fichier", 1: "{count} fichiers"}  # msgfmt -c: rust-format mismatch
    with pytest.raises(ToolError):
        commit_po(po, path)
    assert path.read_bytes() == before


KILLER = textwrap.dedent('''\
    import os, signal, sys
    sys.path.insert(0, sys.argv[1])
    from i18nlib.pofile import commit_po, load_po
    path, step = sys.argv[2], sys.argv[3]
    po = load_po(path)
    po.find("New Tab").msgstr = "Nouvel onglet"
    commit_po(po, __import__("pathlib").Path(path),
              lambda s: os.kill(os.getpid(), signal.SIGKILL) if s == step else None)
''')


@pytest.mark.parametrize("step", ["write", "msgcat", "fsync", "msgfmt", "replace", "done"])
def test_sigkill_at_any_step_leaves_old_or_new(po_dir, tmp_path, step):
    from i18nlib.pofile import __file__ as lib_file
    path = po_dir / "fr.po"
    before = path.read_bytes()
    script = tmp_path / "killer.py"
    script.write_text(KILLER)
    i18n_dir = os.path.dirname(os.path.dirname(lib_file))
    done = subprocess.run([sys.executable, str(script), i18n_dir, str(path), step])
    assert done.returncode == -9
    after = path.read_bytes()
    assert after == before or b'msgstr "Nouvel onglet"' in after
    subprocess.run(["msgfmt", "-c", "-o", os.devnull, str(path)], check=True)
    remove_stale_temps(po_dir, "fr")
    assert not list(po_dir.glob(".fr.po.tmp.*"))


def test_stale_temps_only_for_that_language(po_dir):
    (po_dir / ".fr.po.tmp.123").write_text("x")
    (po_dir / ".de.po.tmp.123").write_text("x")
    assert [p.name for p in remove_stale_temps(po_dir, "fr")] == [".fr.po.tmp.123"]
    assert (po_dir / ".de.po.tmp.123").exists()


def test_language_lock_is_exclusive(tmp_path):
    with language_lock(tmp_path, "fr"):
        fd = os.open(tmp_path / "target/i18n/locks/fr.lock", os.O_RDWR)
        with pytest.raises(BlockingIOError):
            fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
        os.close(fd)
    with language_lock(tmp_path, "fr"):
        pass


def test_render_keeps_header_comment():
    import polib
    po = polib.POFile(wrapwidth=0)
    po.header = "French translations for tililix."
    assert render_po(po).startswith("# French translations for tililix.\n")


def test_commit_checks_accelerators_like_check_py(po_dir):
    import polib
    path = po_dir / "fr.po"
    before = path.read_bytes()
    po = load_po(path)
    po.append(polib.POEntry(msgid="_Quit", msgstr="Quitter"))
    with pytest.raises(ToolError, match="accelerator"):
        commit_po(po, path)
    assert path.read_bytes() == before
