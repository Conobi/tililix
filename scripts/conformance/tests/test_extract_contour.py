"""Tests for extract_contour.py against a tiny fixture tree."""

import subprocess
import sys
import tomllib
from pathlib import Path

SCRIPT = Path(__file__).resolve().parent.parent / "extract_contour.py"

SAMPLE = r'''
#include <catch2/catch.hpp>

TEST_CASE("Screen.Backspace", "[screen]")
{
    auto mock = MockTerm { PageSize { LineCount(2), ColumnCount(5) } };
    mock.writeToScreen("12");
    mock.writeToScreen("\033[1;3H\x1b[2K\r\n");
    mock.writeToScreen("x\ty"sv);
    CHECK(mock.terminal.cursor() == 1);
}

TEST_CASE("Screen.Default size")
{
    auto mock = MockTerm { PageSize { LineCount(24), ColumnCount(80) } };
    mock.writeToScreen("\033c");
}

TEST_CASE("Screen.Not literal")
{
    mock.writeToScreen(someVariable);
}
'''


def run(args):
    return subprocess.run(
        [sys.executable, "-I", str(SCRIPT), *map(str, args)], capture_output=True, text=True
    )


def tree(tmp_path, files):
    root = tmp_path / "contour"
    d = root / "src" / "vtbackend"
    d.mkdir(parents=True)
    for name, text in files.items():
        (d / name).write_text(text)
    return root


def test_contour_cases_go_to_the_given_output_dir_only(tmp_path):
    root = tree(tmp_path, {"Screen_test.cpp": SAMPLE})
    before = sorted(p.relative_to(root) for p in root.rglob("*"))
    out = tmp_path / "out"
    r = run(["--out", out, root])
    assert r.returncode == 0, r.stderr
    assert sorted(p.relative_to(root) for p in root.rglob("*")) == before
    found = {}
    for f in out.glob("*.toml"):
        for c in tomllib.loads(f.read_text())["case"]:
            found[c["name"]] = c
    c = found["contour-screen-backspace"]
    assert (c["rows"], c["cols"]) == (2, 5)
    assert c["input"] == "12\x1b[1;3H\x1b[2K\r\nx\ty"
    assert c["licence"] == "Apache-2.0 (Contour)"
    assert c["authority"] == "contour"
    assert c["oracle"] == "same"
    assert c["source"].startswith("src/vtbackend/Screen_test.cpp:")
    assert found["contour-screen-default-size"]["input"] == "\x1bc"
    assert "ported: 2" in r.stdout
    assert "skipped: 1" in r.stdout


def test_unparseable_file_is_a_counted_skip(tmp_path):
    root = tree(tmp_path, {"Bad_test.cpp": 'TEST_CASE("x") { mock.writeToScreen("abc', "Ok_test.cpp": SAMPLE})
    out = tmp_path / "out"
    r = run(["--out", out, root])
    assert r.returncode == 0, r.stderr
    assert "ported: 2" in r.stdout
    assert "skipped: 2" in r.stdout
    assert not any("bad" in p.name for p in out.glob("*.toml"))


def test_oversize_file_is_refused(tmp_path):
    root = tree(tmp_path, {"Big_test.cpp": "// x\n" * (2 * 1024 * 1024 // 5 + 10)})
    out = tmp_path / "out"
    r = run(["--out", out, root])
    assert r.returncode != 0
    assert "2 MiB" in r.stderr
    assert not out.exists() or not list(out.glob("*.toml"))
