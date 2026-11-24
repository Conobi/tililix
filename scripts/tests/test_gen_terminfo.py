"""gen-terminfo.py: the Zig table parses strictly, differences apply, output is deterministic."""

import importlib.util
import sys
from pathlib import Path

import pytest

ROOT = Path(__file__).resolve().parents[2]
_spec = importlib.util.spec_from_file_location("gen_terminfo", ROOT / "scripts" / "gen-terminfo.py")
gen = importlib.util.module_from_spec(_spec)
sys.modules["gen_terminfo"] = gen
_spec.loader.exec_module(gen)

ZIG = r'''
const std = @import("std");
/// Ghostty's terminfo entry.
pub const ghostty: Source = .{
    .names = &.{
        // a comment mentioning .name = "bogus" must not parse
        "xterm-ghostty",
        "ghostty",
        "Ghostty",
    },
    .capabilities = &.{
        // automatic right margin
        .{ .name = "am", .value = .{ .boolean = {} } },
        .{ .name = "colors", .value = .{ .numeric = 256 } },
        .{ .name = "Smol", .value = .{ .string = "\\E[53m" } },
        .{ .name = "Rmol", .value = .{ .string = "\\E[55m" } },
        .{ .name = "Se", .value = .{ .string = "\\E[0 q" } },
        .{ .name = "acsc", .value = .{ .string = "++\\,\\,--" } },
        .{ .name = "kbs", .value = .{ .string = "^?" } },
        .{ .name = "rs1", .value = .{ .string = "\\E]\\E\\\\\\Ec" } },
    },
};
'''


def with_cap(line):
    """`ZIG` with one extra capability line before the closing of the table."""
    return ZIG.replace("    },\n};", f"        {line}\n    }},\n}};")


def test_the_table_parses_with_comments_and_escapes():
    names, caps = gen.parse_zig(ZIG)
    assert names == ["xterm-ghostty", "ghostty", "Ghostty"]
    assert [c.name for c in caps] == ["am", "colors", "Smol", "Rmol", "Se", "acsc", "kbs", "rs1"]
    by_name = {c.name: c for c in caps}
    assert by_name["am"] == gen.Cap("am", "boolean", "")
    assert by_name["colors"] == gen.Cap("colors", "numeric", "256")
    assert by_name["Smol"].value == r"\E[53m"
    assert by_name["acsc"].value == r"++\,\,--"
    assert by_name["rs1"].value == r"\E]\E\\\Ec"


def test_a_capability_the_pattern_does_not_cover_is_an_error_not_a_skip():
    for line in [
        '.{ .name = "x", .value = .{ .float = 1 } },',
        '.{ .name = "x", .value = .{ .string = \\\\multiline } },',
        '.{ .name = "x", .value = .{ .canceled = {} } },',
    ]:
        with pytest.raises(gen.TerminfoError, match="parsed"):
            gen.parse_zig(with_cap(line))


def test_an_unterminated_string_or_unknown_escape_is_an_error():
    with pytest.raises(gen.TerminfoError):
        gen.parse_zig(with_cap('.{ .name = "x", .value = .{ .string = "abc } },'))
    with pytest.raises(gen.TerminfoError, match="escape"):
        gen.parse_zig(with_cap('.{ .name = "x", .value = .{ .string = "\\u{1b}" } },'))


def test_unescaped_commas_and_control_characters_are_refused():
    for raw in ['"a,b"', '"a\\nb"', '"a\\tb"', '"caf\\xc3\\xa9"']:
        with pytest.raises(gen.TerminfoError, match="value"):
            gen.parse_zig(with_cap(f'.{{ .name = "x", .value = .{{ .string = {raw} }} }},'))


def test_a_malformed_capability_name_is_refused():
    with pytest.raises(gen.TerminfoError, match="name"):
        gen.parse_zig(with_cap('.{ .name = "a b", .value = .{ .boolean = {} } },'))


def test_the_differences_apply():
    names, caps = gen.parse_zig(ZIG)
    out = gen.apply_differences(caps, require=(), overrides={})
    assert [c.name for c in out] == ["am", "colors", "Se", "acsc", "kbs", "rs1"]


def test_a_duplicate_capability_is_refused():
    _, caps = gen.parse_zig(with_cap('.{ .name = "am", .value = .{ .boolean = {} } },'))
    with pytest.raises(gen.TerminfoError, match="twice"):
        gen.apply_differences(caps, require=(), overrides={})


def test_se_must_stay_the_default_cursor_reset():
    _, caps = gen.parse_zig(ZIG.replace(r"\\E[0 q", r"\\E[2 q"))
    with pytest.raises(gen.TerminfoError, match="Se"):
        gen.apply_differences(caps, require=(), overrides={})


def test_a_missing_required_capability_is_refused():
    _, caps = gen.parse_zig(ZIG)
    with pytest.raises(gen.TerminfoError, match="Smulx"):
        gen.apply_differences(caps, require=("Smulx",))


def test_key_overrides_replace_the_value_and_must_name_a_capability():
    _, caps = gen.parse_zig(ZIG)
    out = gen.apply_differences(caps, require=(), overrides={"kbs": r"\177"})
    assert {c.name: c.value for c in out}["kbs"] == r"\177"
    with pytest.raises(gen.TerminfoError, match="override"):
        gen.apply_differences(caps, require=(), overrides={"kzz": "x"})


def test_render_is_exact_and_deterministic():
    _, caps = gen.parse_zig(ZIG)
    caps = gen.apply_differences(caps, require=(), overrides={})
    commit = "e6cf78281dc7f473663b9cf96935f64118866ef6"
    text = gen.render(caps, commit)
    assert text == gen.render(caps, commit)
    lines = text.splitlines()
    head = [i for i, line in enumerate(lines) if not line.startswith("#")][0]
    assert all(line.startswith("# ") for line in lines[:head])
    assert commit in lines[1]
    assert lines[head] == "xterm-tililix-256color|Tililix terminal emulator,"
    assert lines[head + 1:head + 4] == ["\tam,", "\tcolors#256,", "\tSe=\\E[0 q,"]
    assert text.endswith("\trs1=\\E]\\E\\\\\\Ec,\n")

import shutil
import subprocess

SHIPPED = ROOT / gen.OUTPUT


def need_submodule():
    if not (ROOT / gen.SOURCE).exists():
        pytest.skip("Ghostty submodule not checked out")


def test_the_committed_entry_is_not_stale_against_the_submodule():
    need_submodule()
    assert SHIPPED.exists(), "run scripts/gen-terminfo.py"
    assert SHIPPED.read_text(encoding="utf-8") == gen.generate(ROOT), (
        "stale: run scripts/gen-terminfo.py and commit the result"
    )


def test_the_real_table_parses_whole():
    need_submodule()
    _, caps = gen.parse_zig((ROOT / gen.SOURCE).read_text(encoding="utf-8"))
    assert len(caps) > 200
    names = {c.name for c in gen.apply_differences(caps)}
    assert not names & gen.DROPPED
    assert {"Smulx", "Setulc", "Sync", "Se", "Ss", "kf63", "kUP7"} <= names


def test_the_entry_is_named_for_tililix_and_claims_no_overline():
    text = SHIPPED.read_text(encoding="utf-8")
    entry = [l for l in text.splitlines() if not l.startswith("#")]
    assert entry[0] == "xterm-tililix-256color|Tililix terminal emulator,"
    assert not any(l.strip().startswith(("Smol", "Rmol")) for l in entry)
    assert "\tSe=\\E[0 q," in entry


@pytest.mark.skipif(shutil.which("tic") is None or shutil.which("infocmp") is None, reason="needs ncurses tic/infocmp")
def test_the_entry_compiles_with_tic_and_reads_back(tmp_path):
    subprocess.run(["tic", "-x", "-o", str(tmp_path), str(SHIPPED)], check=True, capture_output=True, text=True)
    shown = subprocess.run(
        ["infocmp", "-x", "-A", str(tmp_path), "xterm-tililix-256color"], check=True, capture_output=True, text=True
    ).stdout
    for cap in ("Smulx=", "Setulc=", "Sync=", "Tc,", "Se=\\E[0 q", "kf63="):
        assert cap in shown, cap
    assert "Smol" not in shown and "Rmol" not in shown
