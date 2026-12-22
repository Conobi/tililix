#!/usr/bin/env python3
"""Source lists for the Flatpak build, computed from the repository's own pins.

Library for scripts/flatpak-assemble.py (nothing generated is committed):
  zig_entries            the five libghostty-vt Zig packages, from the Ghostty submodule
  zig_toolchain_entries  Zig itself, from packaging/zig.env
  cargo_entries          one archive per registry crate in Cargo.lock
  rust_entries           the Rust toolchain components, from rust-toolchain.toml's
                         channel and that release's channel manifest

`zig_entries` lists each package unpacked into `vendor/p/<zig hash>` (the layout
`TILILIX_ZIG_SYSTEM_DIR` expects). Names, URLs and Zig hashes come from
deps/libghostty-vt-third-party.json, each hash must appear in a build.zig.zon of the
submodule, and the archive sha256 and destination must agree with Ghostty's own
flatpak/zig-packages.json.

Usage: scripts/gen-flatpak-sources.py --verify-downloads
  Checks the Zig packages' sha256 against the real archives (network), then exits.

Exit: 0 ok, 2 cannot generate (the message says why). Standard library only.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import re
import sys
import tomllib
import urllib.request
from collections.abc import Callable
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
GHOSTTY = ROOT / "crates" / "tililix-vt" / "ghostty"
ZIG_HOST = "https://deps.files.ghostty.org/"
RUST_HOST = "https://static.rust-lang.org/dist/"
MAX_ARCHIVE_BYTES = 128 * 1024 * 1024
ARCHES = ("x86_64", "aarch64")
HASH_RE = re.compile(r"[A-Za-z0-9_.-]{20,80}")
SHA256_RE = re.compile(r"[0-9a-f]{64}")
CRATE_RE = re.compile(r"[A-Za-z0-9_][A-Za-z0-9_.+-]*")


class SourceError(Exception):
    """A source list cannot be generated or fails a cross-check."""


def dump(entries: list[dict]) -> str:
    """Canonical JSON text of a source list (4-space indent, trailing newline)."""
    return json.dumps(entries, indent=4) + "\n"


def zig_entries(ghostty: Path = GHOSTTY) -> list[dict]:
    """Archive sources for libghostty-vt's Zig packages, in the submodule's order."""
    third = json.loads((ghostty / "deps" / "libghostty-vt-third-party.json").read_text(encoding="utf-8"))
    listed = {
        line.strip()
        for line in (ghostty / "deps" / "libghostty-vt.txt").read_text(encoding="utf-8").splitlines()
        if line.strip()
    }
    shipped = {
        e["url"]: e
        for e in json.loads((ghostty / "flatpak" / "zig-packages.json").read_text(encoding="utf-8"))
    }
    zon_files = [ghostty / "build.zig.zon", *sorted((ghostty / "pkg").glob("*/build.zig.zon"))]
    zon = "\n".join(p.read_text(encoding="utf-8") for p in zon_files if p.exists())

    entries = []
    for pkg in third["third_party"]:
        if pkg.get("kind") != "zig-package":
            continue
        url, zig_hash = pkg["url"], pkg["hash"]
        if not url.startswith(ZIG_HOST):
            raise SourceError(f"{pkg['name']}: host of {url} is not {ZIG_HOST}")
        if not HASH_RE.fullmatch(zig_hash):
            raise SourceError(f"{pkg['name']}: malformed Zig hash {zig_hash!r}")
        if f'.hash = "{zig_hash}"' not in zon:
            raise SourceError(f"{pkg['name']}: hash {zig_hash} is not in any build.zig.zon of the submodule")
        if url not in listed:
            raise SourceError(f"{pkg['name']}: {url} is not in deps/libghostty-vt.txt")
        ship = shipped.get(url)
        if ship is None or not ship.get("sha256"):
            raise SourceError(f"{pkg['name']}: no sha256 for {url} in flatpak/zig-packages.json")
        dest = f"vendor/p/{zig_hash}"
        if ship["dest"] != dest:
            raise SourceError(f"{pkg['name']}: dest {ship['dest']!r} in flatpak/zig-packages.json is not {dest!r}")
        entries.append({"type": "archive", "url": url, "dest": dest, "sha256": ship["sha256"]})
    if not entries:
        raise SourceError("the submodule lists no zig-package for libghostty-vt")
    return entries


def download(url: str) -> bytes:
    """Bytes of an https URL, refusing other schemes and oversized bodies."""
    if not url.startswith("https://"):
        raise SourceError(f"refusing non-https URL {url}")
    request = urllib.request.Request(url, headers={"User-Agent": "gen-flatpak-sources/1.0"})
    with urllib.request.urlopen(request, timeout=60) as response:  # noqa: S310 (https checked above)
        data = response.read(MAX_ARCHIVE_BYTES + 1)
    if len(data) > MAX_ARCHIVE_BYTES:
        raise SourceError(f"{url} is larger than {MAX_ARCHIVE_BYTES} bytes")
    return data


def verify_downloads(entries: list[dict], fetch: Callable[[str], bytes] = download) -> None:
    """Raise unless every entry's archive downloads to exactly its sha256."""
    for entry in entries:
        got = hashlib.sha256(fetch(entry["url"])).hexdigest()
        if got != entry["sha256"]:
            raise SourceError(f"{entry['url']}: sha256 is {got}, the list says {entry['sha256']}")


def cargo_entries(lock: Path) -> list[dict]:
    """Sources vendoring every registry crate of `lock`, plus the cargo config using them.

    Same layout as flatpak-cargo-generator (archive, `.cargo-checksum.json`, config),
    but derived from the lock's name, version and checksum alone, offline.
    """
    entries: list[dict] = []
    for pkg in tomllib.loads(lock.read_text(encoding="utf-8"))["package"]:
        source = str(pkg.get("source", ""))
        if source.startswith("git+"):
            raise SourceError(f"{pkg['name']} is a git dependency: vendor it by hand first")
        if not source.startswith("registry+"):
            continue
        name, version, checksum = pkg["name"], pkg["version"], pkg.get("checksum", "")
        if not CRATE_RE.fullmatch(name) or not CRATE_RE.fullmatch(version):
            raise SourceError(f"unsafe crate name or version {name!r} {version!r}")
        if not SHA256_RE.fullmatch(checksum):
            raise SourceError(f"{name} {version} has no valid checksum in Cargo.lock")
        dest = f"cargo/vendor/{name}-{version}"
        entries.append({"type": "archive", "archive-type": "tar-gzip",
                        "url": f"https://static.crates.io/crates/{name}/{name}-{version}.crate",
                        "sha256": checksum, "dest": dest})
        entries.append({"type": "inline", "contents": json.dumps({"package": checksum, "files": {}}),
                        "dest": dest, "dest-filename": ".cargo-checksum.json"})
    entries.append({"type": "inline", "dest": "cargo", "dest-filename": "config",
                    "contents": '[source.vendored-sources]\ndirectory = "cargo/vendor"\n\n'
                                '[source.crates-io]\nreplace-with = "vendored-sources"\n'})
    return entries


def toolchain_channel(toolchain: Path) -> str:
    """The pinned Rust release (X.Y.Z) of a rust-toolchain.toml; `stable` and dates are refused."""
    channel = str(tomllib.loads(toolchain.read_text(encoding="utf-8")).get("toolchain", {}).get("channel", ""))
    if not re.fullmatch(r"\d+\.\d+\.\d+", channel):
        raise SourceError(f"toolchain channel must be a release like 1.95.0, got {channel!r}")
    return channel


def rust_entries(channel_toml: str, version: str) -> list[dict]:
    """Sources for rustc, cargo, llvm-tools and the gnu and musl `rust-std` of each architecture.

    `channel_toml` is static.rust-lang.org's `channel-rust-<version>.toml`; its sums and
    URLs are used as published. Each source unpacks into `dest` (`rustc`, `cargo`,
    `rust-std-gnu`, `rust-std-musl`, `llvm-tools`), where the component's `install.sh` lives.
    """
    pkgs = tomllib.loads(channel_toml).get("pkg", {})
    if not str(pkgs.get("rustc", {}).get("version", "")).startswith(f"{version} ("):
        raise SourceError(f"the channel manifest is not for Rust {version}")
    entries = []
    for arch in ARCHES:
        for dest, pkg, libc in (("rustc", "rustc", "gnu"), ("cargo", "cargo", "gnu"),
                                ("rust-std-gnu", "rust-std", "gnu"), ("rust-std-musl", "rust-std", "musl"),
                                ("llvm-tools", "llvm-tools-preview", "gnu")):
            triple = f"{arch}-unknown-linux-{libc}"
            target = pkgs.get(pkg, {}).get("target", {}).get(triple, {})
            url, digest = target.get("xz_url", ""), target.get("xz_hash", "")
            if not target.get("available") or not url or not digest:
                raise SourceError(f"{pkg} for {triple} is not available in Rust {version}")
            if not url.startswith(RUST_HOST):
                raise SourceError(f"{pkg}: host of {url} is not {RUST_HOST}")
            if not SHA256_RE.fullmatch(digest):
                raise SourceError(f"{pkg} for {triple}: malformed sha256 {digest!r}")
            entries.append({"type": "archive", "archive-type": "tar-xz", "url": url, "sha256": digest,
                            "dest": dest, "only-arches": [arch]})
    return entries


def zig_toolchain_entries(zig_env: str) -> list[dict]:
    """Sources for the Zig compiler of each architecture, from packaging/zig.env's text."""
    pins = dict(line.split("=", 1) for line in zig_env.splitlines() if "=" in line and not line.startswith("#"))
    entries = []
    for arch in ARCHES:
        digest, url = pins.get(f"ZIG_SHA256_{arch}", ""), pins.get(f"ZIG_URL_{arch}", "")
        if not SHA256_RE.fullmatch(digest):
            raise SourceError(f"ZIG_SHA256_{arch} is missing or malformed in zig.env")
        entry: dict = {"type": "archive", "url": url}
        mirror = pins.get(f"ZIG_MIRROR_URL_{arch}")
        if mirror:
            entry["mirror-urls"] = [mirror]
        if not url.startswith("https://") or any(not m.startswith("https://") for m in entry.get("mirror-urls", [])):
            raise SourceError(f"ZIG_URL_{arch} and its mirror must be https URLs")
        entries.append({**entry, "sha256": digest, "only-arches": [arch]})
    return entries


def main(argv: list[str] | None = None) -> int:
    """Entry point; see the module docstring."""
    parser = argparse.ArgumentParser(description=__doc__.split("\n", 1)[0])
    parser.add_argument("--verify-downloads", action="store_true", required=True)
    parser.parse_args(argv)
    try:
        verify_downloads(zig_entries())
    except (SourceError, OSError, KeyError, json.JSONDecodeError) as exc:
        print(f"gen-flatpak-sources: {exc}", file=sys.stderr)
        return 2
    print("gen-flatpak-sources: Zig archives match their sha256")
    return 0


if __name__ == "__main__":
    sys.exit(main())
