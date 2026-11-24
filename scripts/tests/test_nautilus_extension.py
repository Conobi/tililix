"""data/nautilus/tililix.py: item rules, argv, locale dir, translations, a real launch, a real-typelib load."""

import importlib.util
import os
import shutil
import stat
import subprocess
import sys
import textwrap
from pathlib import Path

import pytest

ROOT = Path(__file__).resolve().parents[2]
EXTENSION = ROOT / "data" / "nautilus" / "tililix.py"
_spec = importlib.util.spec_from_file_location("tililix_nautilus", EXTENSION)
ext = importlib.util.module_from_spec(_spec)
sys.modules["tililix_nautilus"] = ext
_spec.loader.exec_module(ext)

SYSTEM_PYTHON = "/usr/bin/python3"


def test_a_single_folder_gets_an_item(tmp_path):
    assert ext.folder_to_open(str(tmp_path), True) == str(tmp_path)


@pytest.mark.parametrize(
    "path, is_directory, count",
    [
        ("/srv/data/file.txt", False, 1),
        (None, True, 1),
        ("", True, 1),
        ("/srv/data", True, 2),
        ("/srv/data", True, 0),
        ("relative/dir", True, 1),
    ],
)
def test_other_locations_get_no_item(path, is_directory, count):
    assert ext.folder_to_open(path, is_directory, count) is None


def test_argv_passes_the_path_as_bytes_after_the_flag():
    assert ext.launch_argv("/usr/bin/tililix", "/srv/data/My Docs") == [
        "/usr/bin/tililix", "--cwd", b"/srv/data/My Docs",
    ]


def test_argv_keeps_non_utf8_bytes():
    path = os.fsdecode(b"/tmp/caf\xe9-\xff")
    assert ext.launch_argv("tililix", path)[2] == b"/tmp/caf\xe9-\xff"


def test_locale_dir_of_a_plain_install(tmp_path):
    file = tmp_path / "share/nautilus-python/extensions/tililix.py"
    file.parent.mkdir(parents=True)
    file.touch()
    assert ext.locale_dir(str(file)) == (tmp_path / "share/locale").resolve()


def test_locale_dir_follows_a_symlinked_install(tmp_path):
    real = tmp_path / "store/share/nautilus-python/extensions/tililix.py"
    real.parent.mkdir(parents=True)
    real.touch()
    profile = tmp_path / "profile/share/nautilus-python/extensions"
    profile.mkdir(parents=True)
    link = profile / "tililix.py"
    link.symlink_to(real)
    assert ext.locale_dir(str(link)) == (tmp_path / "store/share/locale").resolve()


def _compile_catalogue(localedir: Path, lang: str, entries: str) -> None:
    po = localedir / f"{lang}.po"
    localedir.mkdir(parents=True, exist_ok=True)
    po.write_text(
        'msgid ""\nmsgstr ""\n"Content-Type: text/plain; charset=UTF-8\\n"\n\n' + entries,
        encoding="utf-8",
    )
    mo = localedir / lang / "LC_MESSAGES" / "tililix.mo"
    mo.parent.mkdir(parents=True)
    subprocess.run(["msgfmt", "-o", str(mo), str(po)], check=True)


@pytest.mark.skipif(shutil.which("msgfmt") is None, reason="msgfmt missing")
def test_translation_comes_from_a_compiled_catalogue(tmp_path, monkeypatch):
    _compile_catalogue(
        tmp_path / "share/locale", "fr",
        'msgctxt "files-menu"\nmsgid "Open in Tililix"\nmsgstr "Ouvrir dans Tililix"\n',
    )
    monkeypatch.setenv("LANGUAGE", "fr")
    ext.translator.cache_clear()
    pgettext = ext.translator(tmp_path / "share/locale").pgettext
    assert pgettext("files-menu", "Open in Tililix") == "Ouvrir dans Tililix"
    assert pgettext("other-context", "Open in Tililix") == "Open in Tililix"


def test_translation_falls_back_to_english_without_catalogue(tmp_path, monkeypatch):
    monkeypatch.setenv("LANGUAGE", "fr")
    ext.translator.cache_clear()
    pgettext = ext.translator(tmp_path / "no-locale").pgettext
    assert pgettext("files-menu", "Open Tililix Here") == "Open Tililix Here"


def test_launch_runs_a_detached_tililix_with_the_path(tmp_path, monkeypatch):
    out = tmp_path / "argv"
    fake = tmp_path / "bin" / "tililix"
    fake.parent.mkdir()
    fake.write_text(
        '#!/bin/sh\nprintf "%s\\n" "$@" > "$OUT.tmp" && mv "$OUT.tmp" "$OUT"\n'
        'ls -l /proc/$$/fd/0 >> "$OUT.fds"\n'
    )
    fake.chmod(fake.stat().st_mode | stat.S_IXUSR)
    folder = tmp_path / "My Docs \xe9"
    folder.mkdir()
    monkeypatch.setenv("PATH", f"{fake.parent}{os.pathsep}{os.environ['PATH']}")
    monkeypatch.setenv("OUT", str(out))

    found = ext.find_tililix()
    assert found == str(fake)
    thread = ext.launch(found, str(folder))
    assert thread is not None
    thread.join(timeout=30)
    assert not thread.is_alive()
    assert out.read_text(encoding="utf-8").splitlines() == ["--cwd", str(folder)]
    assert "/dev/null" in (tmp_path / "argv.fds").read_text()


def test_launch_logs_a_failing_spawn_without_raising(tmp_path, caplog):
    assert ext.launch(str(tmp_path / "missing"), str(tmp_path)) is None
    assert "could not start tililix" in caplog.text


def test_launch_logs_a_non_zero_exit(tmp_path, caplog):
    fake = tmp_path / "tililix"
    fake.write_text("#!/bin/sh\nexit 3\n")
    fake.chmod(0o755)
    thread = ext.launch(str(fake), str(tmp_path))
    thread.join(timeout=30)
    assert "status 3" in caplog.text


def test_find_tililix_is_none_when_not_on_path(tmp_path, monkeypatch):
    monkeypatch.setenv("PATH", str(tmp_path))
    assert ext.find_tililix() is None


LOAD_SCRIPT = textwrap.dedent(
    """
    import importlib.util, sys
    import gi
    try:
        gi.require_version("Nautilus", "4.1")
    except ValueError:
        gi.require_version("Nautilus", "4.0")
    from gi.repository import Nautilus
    spec = importlib.util.spec_from_file_location("tililix_ext", sys.argv[1])
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    providers = [
        v for v in vars(mod).values()
        if isinstance(v, type) and issubclass(v, Nautilus.MenuProvider) and v.__module__ == mod.__name__
    ]
    assert len(providers) == 1, providers
    provider = providers[0]()
    assert provider.get_file_items([]) == []
    assert provider.get_file_items(None, []) == []
    print("ok")
    """
)


def test_the_extension_loads_with_the_real_nautilus_typelib():
    if not os.access(SYSTEM_PYTHON, os.X_OK):
        pytest.skip(f"{SYSTEM_PYTHON} missing")
    probe = subprocess.run(
        [SYSTEM_PYTHON, "-c", 'import gi\ntry: gi.require_version("Nautilus","4.1")\n'
         'except ValueError: gi.require_version("Nautilus","4.0")\nfrom gi.repository import Nautilus'],
        capture_output=True,
    )
    if probe.returncode != 0:
        pytest.skip("gi or the Nautilus typelib is missing")
    run = subprocess.run(
        [SYSTEM_PYTHON, "-I", "-c", LOAD_SCRIPT, str(EXTENSION)],
        capture_output=True, text=True,
    )
    assert run.returncode == 0, run.stderr
    assert run.stdout.strip() == "ok"
