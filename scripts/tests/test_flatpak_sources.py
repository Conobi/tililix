"""gen-flatpak-sources.py: every source list is computed from a repository pin and cross-checked."""

import hashlib
import importlib.util
import json
import re
import sys
import tomllib
from pathlib import Path

import pytest

ROOT = Path(__file__).resolve().parents[2]
_spec = importlib.util.spec_from_file_location("gen_flatpak_sources", ROOT / "scripts" / "gen-flatpak-sources.py")
gen = importlib.util.module_from_spec(_spec)
sys.modules["gen_flatpak_sources"] = gen
_spec.loader.exec_module(gen)

HASH = "uucode-0.2.0-ZZjBPm6FVgBcY-79AHV8ckQj86z0JwOyVyj89VeZrEiv"
URL = "https://deps.files.ghostty.org/uucode-1fb73433bba5d93366c57f23ff2e9d7939746500.tar.gz"
SHA = "9e574f5b72c07f426eb31e2604860f22ba0fc5f9ccb44ef44e3212a5e9001828"


def make_ghostty(tmp_path, *, zon_hash=HASH, shipped_dest=None, shipped_url=URL, host=None, kind="zig-package"):
    """A minimal fake submodule tree with one package."""
    g = tmp_path / "ghostty"
    (g / "deps").mkdir(parents=True)
    (g / "flatpak").mkdir()
    (g / "pkg" / "x").mkdir(parents=True)
    url = URL if host is None else URL.replace("https://deps.files.ghostty.org", host)
    (g / "deps" / "libghostty-vt-third-party.json").write_text(json.dumps({"third_party": [
        {"name": "simdutf", "kind": "vendored", "url": "https://github.com/simdutf/simdutf"},
        {"name": "uucode", "kind": kind, "url": url, "hash": HASH},
    ]}))
    (g / "deps" / "libghostty-vt.txt").write_text(url + "\n")
    (g / "flatpak" / "zig-packages.json").write_text(json.dumps([
        {"type": "archive", "url": shipped_url, "dest": shipped_dest or f"vendor/p/{HASH}", "sha256": SHA},
        {"type": "archive", "url": "https://deps.files.ghostty.org/other.tar.gz", "dest": "vendor/p/other", "sha256": "0" * 64},
    ]))
    (g / "build.zig.zon").write_text(f'.uucode = .{{ .url = "{url}", .hash = "{zon_hash}" }},')
    (g / "pkg" / "x" / "build.zig.zon").write_text("")
    return g


def test_zig_entries_are_built_from_the_submodule(tmp_path):
    entries = gen.zig_entries(make_ghostty(tmp_path))
    assert entries == [{"type": "archive", "url": URL, "dest": f"vendor/p/{HASH}", "sha256": SHA}]


def test_vendored_packages_are_not_listed(tmp_path):
    assert all("simdutf" not in e["url"] for e in gen.zig_entries(make_ghostty(tmp_path)))


def test_a_hash_missing_from_every_zon_is_refused(tmp_path):
    with pytest.raises(gen.SourceError, match="not in any build.zig.zon"):
        gen.zig_entries(make_ghostty(tmp_path, zon_hash="uucode-0.2.0-OTHER"))


def test_a_url_ghostty_does_not_ship_a_sum_for_is_refused(tmp_path):
    with pytest.raises(gen.SourceError, match="no sha256"):
        gen.zig_entries(make_ghostty(tmp_path, shipped_url="https://deps.files.ghostty.org/else.tar.gz"))


def test_a_destination_that_disagrees_with_the_hash_is_refused(tmp_path):
    with pytest.raises(gen.SourceError, match="dest"):
        gen.zig_entries(make_ghostty(tmp_path, shipped_dest="vendor/p/wrong"))


def test_only_ghostty_hosts_are_accepted(tmp_path):
    with pytest.raises(gen.SourceError, match="host"):
        gen.zig_entries(make_ghostty(tmp_path, host="https://evil.example"))


def test_verify_downloads_accepts_a_matching_archive():
    entries = [{"type": "archive", "url": URL, "dest": "d", "sha256": hashlib.sha256(b"x").hexdigest()}]
    gen.verify_downloads(entries, fetch=lambda url: b"x")


def test_verify_downloads_refuses_a_different_archive():
    entries = [{"type": "archive", "url": URL, "dest": "d", "sha256": hashlib.sha256(b"x").hexdigest()}]
    with pytest.raises(gen.SourceError, match="sha256"):
        gen.verify_downloads(entries, fetch=lambda url: b"y")


def test_the_real_submodule_yields_the_five_libghostty_vt_packages():
    ghostty = ROOT / "crates" / "tililix-vt" / "ghostty"
    if not (ghostty / "deps").is_dir():
        pytest.skip("submodule not initialised")
    names = sorted(e["url"].rsplit("/", 1)[1].split("-")[0] for e in gen.zig_entries(ghostty))
    assert names == ["aro", "highway", "translate_c", "uucode", "wuffs"]


LOCK = """
version = 4

[[package]]
name = "tililix-core"
version = "0.0.0-dev"

[[package]]
name = "adler2"
version = "2.0.1"
source = "registry+https://github.com/rust-lang/crates.io-index"
checksum = "320119579fcad9c21884f5c4861d16174d0e06250625266f50fe6898340abefa"
"""
ADLER = "320119579fcad9c21884f5c4861d16174d0e06250625266f50fe6898340abefa"


def test_cargo_entries_vendor_every_registry_crate(tmp_path):
    lock = tmp_path / "Cargo.lock"
    lock.write_text(LOCK)
    assert gen.cargo_entries(lock) == [
        {"type": "archive", "archive-type": "tar-gzip",
         "url": "https://static.crates.io/crates/adler2/adler2-2.0.1.crate",
         "sha256": ADLER, "dest": "cargo/vendor/adler2-2.0.1"},
        {"type": "inline", "contents": json.dumps({"package": ADLER, "files": {}}),
         "dest": "cargo/vendor/adler2-2.0.1", "dest-filename": ".cargo-checksum.json"},
        {"type": "inline", "dest": "cargo", "dest-filename": "config",
         "contents": '[source.vendored-sources]\ndirectory = "cargo/vendor"\n\n'
                     '[source.crates-io]\nreplace-with = "vendored-sources"\n'},
    ]


def test_a_git_dependency_is_refused(tmp_path):
    lock = tmp_path / "Cargo.lock"
    lock.write_text(LOCK + '\n[[package]]\nname = "g"\nversion = "1.0.0"\nsource = "git+https://example.org/g#abc"\n')
    with pytest.raises(gen.SourceError, match="git"):
        gen.cargo_entries(lock)


def test_a_registry_crate_without_a_checksum_is_refused(tmp_path):
    lock = tmp_path / "Cargo.lock"
    lock.write_text(LOCK.replace(f'checksum = "{ADLER}"\n', ""))
    with pytest.raises(gen.SourceError, match="checksum"):
        gen.cargo_entries(lock)


def test_a_crate_name_that_could_escape_the_vendor_directory_is_refused(tmp_path):
    lock = tmp_path / "Cargo.lock"
    lock.write_text(LOCK.replace('name = "adler2"', 'name = "../evil"'))
    with pytest.raises(gen.SourceError, match="name"):
        gen.cargo_entries(lock)


def test_the_real_lock_vendors_every_registry_crate():
    lock = tomllib.loads((ROOT / "Cargo.lock").read_text(encoding="utf-8"))["package"]
    registry = [p for p in lock if str(p.get("source", "")).startswith("registry+")]
    entries = gen.cargo_entries(ROOT / "Cargo.lock")
    assert len(entries) == 2 * len(registry) + 1


CHANNEL = (Path(__file__).parent / "fixtures" / "channel-rust-1.95.0.toml").read_text(encoding="utf-8")


def test_rust_entries_cover_both_arches_with_gnu_and_musl_std():
    entries = gen.rust_entries(CHANNEL, "1.95.0")
    by_arch = {}
    for e in entries:
        assert e["only-arches"] in (["x86_64"], ["aarch64"])
        by_arch.setdefault(e["only-arches"][0], {})[e["dest"]] = e
    assert set(by_arch) == {"x86_64", "aarch64"}
    for arch, parts in by_arch.items():
        assert set(parts) == {"rustc", "cargo", "rust-std-gnu", "rust-std-musl", "llvm-tools"}
        assert parts["llvm-tools"]["url"].endswith(f"/llvm-tools-1.95.0-{arch}-unknown-linux-gnu.tar.xz")
        assert parts["rustc"]["url"].endswith(f"/rustc-1.95.0-{arch}-unknown-linux-gnu.tar.xz")
        assert parts["rust-std-musl"]["url"].endswith(f"/rust-std-1.95.0-{arch}-unknown-linux-musl.tar.xz")
        for e in parts.values():
            assert e["type"] == "archive" and e["archive-type"] == "tar-xz"
            assert e["url"].startswith("https://static.rust-lang.org/dist/")
            assert re.fullmatch(r"[0-9a-f]{64}", e["sha256"])


def test_rust_entries_take_the_sum_from_the_channel_manifest():
    entries = gen.rust_entries(CHANNEL, "1.95.0")
    x86 = next(e for e in entries if e["dest"] == "rustc" and e["only-arches"] == ["x86_64"])
    assert x86["sha256"] == "8426a3d170a5879f5682f5fbdd024a1779b3951e7baba685af2d6dc32a6dfc15"


def test_a_channel_manifest_for_another_version_is_refused():
    with pytest.raises(gen.SourceError, match="1.96.0"):
        gen.rust_entries(CHANNEL, "1.96.0")


def test_a_component_missing_from_the_channel_is_refused():
    broken = CHANNEL.replace('[pkg.rust-std.target.aarch64-unknown-linux-musl]\navailable = true',
                             '[pkg.rust-std.target.aarch64-unknown-linux-musl]\navailable = false')
    with pytest.raises(gen.SourceError, match="aarch64-unknown-linux-musl"):
        gen.rust_entries(broken, "1.95.0")


def test_a_download_url_outside_the_rust_dist_host_is_refused():
    evil = CHANNEL.replace("https://static.rust-lang.org/dist/2026-04-16/cargo-1.95.0-x86_64",
                           "https://evil.example/cargo-1.95.0-x86_64")
    with pytest.raises(gen.SourceError, match="host"):
        gen.rust_entries(evil, "1.95.0")


@pytest.mark.parametrize("channel", ["stable", "nightly-2026-01-01", "1.95", "1.95.0-beta", ""])
def test_only_a_numeric_release_channel_is_accepted(tmp_path, channel):
    toml = tmp_path / "rust-toolchain.toml"
    toml.write_text(f'[toolchain]\nchannel = "{channel}"\n')
    with pytest.raises(gen.SourceError, match="channel"):
        gen.toolchain_channel(toml)


def test_the_real_toolchain_channel_is_a_release():
    assert re.fullmatch(r"\d+\.\d+\.\d+", gen.toolchain_channel(ROOT / "rust-toolchain.toml"))


ZIG_ENV = """# comment
ZIG_VERSION=0.17.1
ZIG_SHA256_x86_64=%s
ZIG_URL_x86_64=https://ziglang.org/download/0.17.1/zig-x86_64-linux-0.17.1.tar.xz
ZIG_MIRROR_URL_x86_64=https://pkg.hexops.org/zig/zig-x86_64-linux-0.17.1.tar.xz
ZIG_SHA256_aarch64=%s
ZIG_URL_aarch64=https://ziglang.org/download/0.17.1/zig-aarch64-linux-0.17.1.tar.xz
ZIG_MIRROR_URL_aarch64=https://pkg.hexops.org/zig/zig-aarch64-linux-0.17.1.tar.xz
""" % ("a" * 64, "b" * 64)


def test_zig_toolchain_entries_follow_zig_env_for_both_arches():
    assert gen.zig_toolchain_entries(ZIG_ENV) == [
        {"type": "archive", "url": "https://ziglang.org/download/0.17.1/zig-x86_64-linux-0.17.1.tar.xz",
         "mirror-urls": ["https://pkg.hexops.org/zig/zig-x86_64-linux-0.17.1.tar.xz"],
         "sha256": "a" * 64, "only-arches": ["x86_64"]},
        {"type": "archive", "url": "https://ziglang.org/download/0.17.1/zig-aarch64-linux-0.17.1.tar.xz",
         "mirror-urls": ["https://pkg.hexops.org/zig/zig-aarch64-linux-0.17.1.tar.xz"],
         "sha256": "b" * 64, "only-arches": ["aarch64"]},
    ]


def test_a_missing_zig_pin_is_refused():
    with pytest.raises(gen.SourceError, match="ZIG_SHA256_aarch64"):
        gen.zig_toolchain_entries(ZIG_ENV.replace("ZIG_SHA256_aarch64", "OTHER"))


def test_a_malformed_zig_sum_is_refused():
    with pytest.raises(gen.SourceError, match="ZIG_SHA256_x86_64"):
        gen.zig_toolchain_entries(ZIG_ENV.replace("a" * 64, "xyz"))


def test_a_non_https_zig_url_is_refused():
    with pytest.raises(gen.SourceError, match="https"):
        gen.zig_toolchain_entries(ZIG_ENV.replace("https://ziglang.org", "http://ziglang.org"))
