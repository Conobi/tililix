"""Tests for port_ghostty.py, driven by tiny Zig fixtures written to tmp_path."""

import subprocess
import sys
import tomllib
from pathlib import Path

HERE = Path(__file__).resolve().parent
SCRIPT = HERE.parent / "port_ghostty.py"
ROOT = HERE.parents[2]
SUBMODULE = ROOT / "crates/tililix-vt/ghostty/src/terminal"

FIXTURE = '''const std = @import("std");

test "Terminal: insertLines simple" {
    const alloc = testing.allocator;
    var t = try init(io_impl, alloc, .{ .rows = 5, .cols = 5 });
    defer t.deinit(alloc);

    try t.printString("ABC");
    t.carriageReturn();
    try t.linefeed();
    try t.printString("DEF");
    t.setCursorPos(2, 3);
    t.insertLines(1);
    try testing.expect(t.isDirty(.{ .active = .{ .x = 0, .y = 1 } }));
    const str = try t.plainString(testing.allocator);
    try testing.expectEqualStrings("ABC\\n\\nDEF", str);
}

test "Terminal: erase and scroll" {
    var t = try init(io_impl, alloc, .{ .cols = 8, .rows = 4 });
    defer t.deinit(alloc);
    try t.print('x');
    try t.print(0x1F600);
    t.eraseDisplay(.below, false);
    t.eraseDisplay(.complete, true);
    t.eraseLine(.left, false);
    t.eraseChars(2);
    t.scrollUp(2);
    t.scrollDown(1);
    t.setTopAndBottomMargin(2, 3);
    try t.setAttribute(.bold);
    try t.setAttribute(.{ .direct_color_fg = .{ .r = 1, .g = 2, .b = 3 } });
    t.saveCursor();
    t.restoreCursor();
    for ("hi") |c| try t.print(c);
}

test "Terminal: weird thing" {
    var t = try init(io_impl, alloc, .{ .rows = 5, .cols = 5 });
    try t.print('a');
    t.mysteryCall(3);
}

test "Terminal: weird thing" {
    var t = try init(io_impl, alloc, .{ .rows = 5, .cols = 5 });
    try t.print('b');
}

test "Terminal: resize is skipped" {
    var t = try init(io_impl, alloc, .{ .rows = 5, .cols = 5 });
    try t.print('a');
    try t.resize(alloc, 10, 5);
}

test "Terminal: lone surrogate" {
    var t = try init(io_impl, alloc, .{ .rows = 5, .cols = 5 });
    try t.print(0xD800);
}
'''


def run(args, **kw):
    return subprocess.run(
        [sys.executable, "-I", str(SCRIPT), *map(str, args)],
        capture_output=True,
        text=True,
        **kw,
    )


def port(tmp_path, text=FIXTURE, name="Terminal.zig"):
    src = tmp_path / "in"
    src.mkdir(exist_ok=True)
    (src / name).write_text(text)
    out = tmp_path / "out"
    r = run(["--out", out, src / name])
    return r, out


def cases(out):
    found = {}
    for f in sorted(out.glob("*.toml")):
        for c in tomllib.loads(f.read_text())["case"]:
            found[c["name"]] = c
    return found


def test_maps_print_and_cursor_calls(tmp_path):
    r, out = port(tmp_path)
    assert r.returncode == 0, r.stderr
    c = cases(out)["ghostty-terminal-insertlines-simple"]
    assert (c["rows"], c["cols"]) == (5, 5)
    # exact stream: printString, CR, LF, printString("DEF"), CUP, IL
    assert c["input"] == "ABC\r\nDEF\x1b[2;3H\x1b[1L"


def test_maps_erase_and_scroll_calls(tmp_path):
    r, out = port(tmp_path)
    c = cases(out)["ghostty-terminal-erase-and-scroll"]
    assert (c["rows"], c["cols"]) == (4, 8)
    assert c["input"] == (
        "x\U0001F600\x1b[0J\x1b[?2J\x1b[1K\x1b[2X\x1b[2S\x1b[1T\x1b[2;3r"
        "\x1b[1m\x1b[38;2;1;2;3m\x1b7\x1b8hi"
    )


def test_unknown_call_is_a_counted_skip(tmp_path):
    r, out = port(tmp_path)
    assert "ported: 4" in r.stdout
    assert "mysteryCall" in r.stdout
    assert "resize" in r.stdout
    assert not any("weird" in n and "mystery" in n for n in cases(out))


def test_oversize_zig_file_is_refused(tmp_path):
    big = "// pad\n" * (2 * 1024 * 1024 // 7 + 10)
    r, out = port(tmp_path, big)
    assert r.returncode != 0
    assert "2 MiB" in r.stderr
    assert not out.exists() or not list(out.glob("*.toml"))


def test_more_than_600_tests_is_refused(tmp_path):
    many = "".join(
        f'test "Terminal: t{i}" {{\n    var t = try init(a, b, .{{ .rows = 2, .cols = 2 }});\n}}\n'
        for i in range(601)
    )
    r, out = port(tmp_path, many)
    assert r.returncode != 0
    assert "600" in r.stderr
    assert not out.exists() or not list(out.glob("*.toml"))


def test_output_is_deterministic(tmp_path):
    src = tmp_path / "in"
    src.mkdir()
    (src / "Terminal.zig").write_text(FIXTURE)
    outs = []
    for n in ("a", "b"):
        assert run(["--out", tmp_path / n, src / "Terminal.zig"]).returncode == 0
        outs.append({f.name: f.read_bytes() for f in (tmp_path / n).iterdir()})
    assert outs[0] == outs[1] and outs[0]


def test_never_writes_next_to_its_input(tmp_path):
    src = tmp_path / "in"
    src.mkdir()
    (src / "Terminal.zig").write_text(FIXTURE)
    r = run(["--out", src, src / "Terminal.zig"])
    assert r.returncode != 0
    assert [p.name for p in src.iterdir()] == ["Terminal.zig"]
    r = run(["--out", tmp_path / "out", src / "Terminal.zig"])
    assert r.returncode == 0
    assert sorted(p.name for p in src.iterdir()) == ["Terminal.zig"]


def test_case_has_provenance_and_licence(tmp_path):
    r, out = port(tmp_path)
    c = cases(out)["ghostty-terminal-insertlines-simple"]
    assert c["source"] == 'Terminal.zig:3 test "Terminal: insertLines simple"'
    assert c["licence"] == "MIT (Ghostty)"
    assert c["authority"] == "ghostty"
    assert c["oracle"] == "same"
    text = next(out.glob("*.toml")).read_text()
    assert text.startswith(
        "# Streams ported from Ghostty's unit tests (MIT licence, Copyright Mitchell "
        "Hashimoto, Ghostty contributors).\n"
        "# Generated by scripts/conformance/port_ghostty.py: do not edit.\n"
    )


def test_case_names_are_unique_kebab(tmp_path):
    import re

    r, out = port(tmp_path)
    names = [c["name"] for c in cases(out).values()]
    assert len(names) == len(set(names))
    for n in names:
        assert re.fullmatch(r"[a-z0-9]+(-[a-z0-9]+)*", n) and len(n) <= 80
    assert "ghostty-terminal-weird-thing" in names
    assert "ghostty-terminal-weird-thing-2" not in names  # first one was skipped


def test_non_utf8_stream_uses_input_hex(tmp_path):
    r, out = port(tmp_path)
    c = cases(out)["ghostty-terminal-lone-surrogate"]
    assert "input" not in c
    assert c["input_hex"] == "eda080"


def test_dedup_gets_numeric_suffix(tmp_path):
    text = 'test "Terminal: dup" {\n    var t = try init(a, b, .{ .rows = 2, .cols = 2 });\n    try t.print(\'a\');\n}\n' * 2
    r, out = port(tmp_path, text)
    assert {"ghostty-terminal-dup", "ghostty-terminal-dup-2"} <= set(cases(out))


def test_committed_ghostty_cases_are_current(tmp_path):
    files = [SUBMODULE / "Terminal.zig", SUBMODULE / "Screen.zig"]
    if not all(f.is_file() for f in files):
        import pytest

        pytest.skip("Ghostty submodule source is absent")
    out = tmp_path / "regen"
    r = run(["--out", out, *files])
    assert r.returncode == 0, r.stderr
    committed = ROOT / "conformance/cases/ghostty"
    assert sorted(p.name for p in out.glob("*.toml")) == sorted(
        p.name for p in committed.glob("*.toml")
    )
    for f in out.glob("*.toml"):
        assert f.read_bytes() == (committed / f.name).read_bytes(), f.name
