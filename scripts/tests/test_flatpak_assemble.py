"""flatpak-assemble.py: the generated sub-manifests, the source entry and the refusals."""

import hashlib
import importlib.util
import json
import sys
from pathlib import Path

import pytest

ROOT = Path(__file__).resolve().parents[2]
_spec = importlib.util.spec_from_file_location("flatpak_assemble", ROOT / "scripts" / "flatpak-assemble.py")
asm = importlib.util.module_from_spec(_spec)
sys.modules["flatpak_assemble"] = asm
_spec.loader.exec_module(asm)

SUMS = "{}  tililix-2.0.1-src.tar.zst\n{}  SHA256SUMS-other\n"
CHANNEL = (Path(__file__).parent / "fixtures" / "channel-rust-1.95.0.toml").read_text(encoding="utf-8")
GENERATED = ("tililix-src.json", "cargo-sources.json", "zig-packages-vt.json", "rust.json", "zig.json")

needs_submodule = pytest.mark.skipif(
    not (ROOT / "crates" / "tililix-vt" / "ghostty" / "deps").is_dir(), reason="submodule not initialised"
)


def fake_tarball(tmp_path, version="2.0.1"):
    tarball = tmp_path / f"tililix-{version}-src.tar.zst"
    tarball.write_bytes(b"not really a tarball")
    return tarball


def run(tmp_path, **kwargs):
    out = tmp_path / "out"
    kwargs.setdefault("tarball", fake_tarball(tmp_path))
    asm.assemble(out, "2.0.1", channel_toml=CHANNEL, **kwargs)
    return out


def test_local_mode_copies_the_tarball_and_pins_its_sum(tmp_path):
    out = run(tmp_path)
    tarball = tmp_path / "tililix-2.0.1-src.tar.zst"
    entry = json.loads((out / "tililix-src.json").read_text())
    assert entry == [{
        "type": "archive", "archive-type": "tar-zst", "path": "tililix-2.0.1-src.tar.zst",
        "sha256": hashlib.sha256(tarball.read_bytes()).hexdigest(),
    }]
    assert (out / "tililix-2.0.1-src.tar.zst").read_bytes() == tarball.read_bytes()


def test_release_mode_uses_the_published_url_and_the_sum_from_sha256sums(tmp_path):
    out = run(tmp_path, tarball=None, sums=SUMS.format("a" * 64, "b" * 64))
    entry = json.loads((out / "tililix-src.json").read_text())
    assert len(entry) == 1
    assert entry[0]["url"] == "https://github.com/Conobi/tililix/releases/download/v2.0.1/tililix-2.0.1-src.tar.zst"
    assert entry[0]["sha256"] == "a" * 64 and entry[0]["archive-type"] == "tar-zst"


def test_release_mode_lets_flathubs_bot_find_new_releases(tmp_path):
    out = run(tmp_path, tarball=None, sums=SUMS.format("a" * 64, "b" * 64))
    checker = json.loads((out / "tililix-src.json").read_text())[0]["x-checker-data"]
    assert checker["type"] == "json" and checker["is-main-source"] is True
    assert checker["url"] == "https://api.github.com/repos/Conobi/tililix/releases/latest"
    assert "tag_name" in checker["version-query"] and "src.tar.zst" in checker["url-query"]


def test_local_mode_has_no_update_checker(tmp_path):
    assert "x-checker-data" not in json.loads((run(tmp_path) / "tililix-src.json").read_text())[0]


def test_release_mode_needs_the_tarball_in_sha256sums(tmp_path):
    with pytest.raises(asm.AssembleError, match="tililix-2.0.1-src.tar.zst"):
        asm.assemble(tmp_path / "out", "2.0.1", sums="c" * 64 + "  other.deb\n", channel_toml=CHANNEL)


def test_the_manifest_is_copied_verbatim_with_no_version_rewrite(tmp_path):
    out = run(tmp_path)
    assert (out / "bi.cono.tililix.Tililix.yml").read_bytes() == \
        (ROOT / "packaging/flatpak/bi.cono.tililix.Tililix.yml").read_bytes()


@needs_submodule
def test_every_generated_file_is_written_and_valid_json(tmp_path):
    out = run(tmp_path)
    for name in GENERATED:
        assert isinstance(json.loads((out / name).read_text()), list), name


@needs_submodule
def test_the_generated_lists_come_from_the_repository_pins(tmp_path):
    out = run(tmp_path)
    zig = json.loads((out / "zig.json").read_text())
    pins = (ROOT / "packaging" / "zig.env").read_text()
    for entry in zig:
        assert entry["sha256"] in pins and entry["url"] in pins
    rust = json.loads((out / "rust.json").read_text())
    assert {e["dest"] for e in rust} == {"rustc", "cargo", "rust-std-gnu", "rust-std-musl", "llvm-tools"}
    assert all(e["dest"].split("/")[0] == "cargo" for e in json.loads((out / "cargo-sources.json").read_text()))
    assert all(e["dest"].startswith("vendor/p/") for e in json.loads((out / "zig-packages-vt.json").read_text()))


@needs_submodule
def test_a_channel_manifest_for_another_release_is_refused(tmp_path):
    other = CHANNEL.replace('"1.95.0 (', '"1.94.0 (')
    with pytest.raises(asm.AssembleError, match="1.95.0"):
        asm.assemble(tmp_path / "out", "2.0.1", tarball=fake_tarball(tmp_path), channel_toml=other)


@pytest.mark.parametrize("bad", ["2.0", "v2.0.1", "2.0.1-rc1", "2.0.1; rm", ""])
def test_a_malformed_version_is_refused(tmp_path, bad):
    with pytest.raises(asm.AssembleError, match="version"):
        asm.assemble(tmp_path / "out", bad, tarball=fake_tarball(tmp_path), channel_toml=CHANNEL)


def test_a_non_empty_output_directory_is_refused(tmp_path):
    out = tmp_path / "out"
    out.mkdir()
    (out / "keep").write_text("x")
    with pytest.raises(asm.AssembleError, match="not empty"):
        asm.assemble(out, "2.0.1", tarball=fake_tarball(tmp_path), channel_toml=CHANNEL)
