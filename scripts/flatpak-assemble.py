#!/usr/bin/env python3
"""Build the directory flatpak-builder (and any Flathub-style submission) consumes.

The committed manifest names five source lists that are never committed, so no pin is
kept by hand: this script computes them from the repository's own pins and writes
them next to a verbatim copy of the manifest.

  tililix-src.json       the source tarball (local copy, or the published release asset)
  cargo-sources.json     the crates of Cargo.lock
  zig-packages-vt.json   libghostty-vt's Zig packages, from the Ghostty submodule
  rust.json              rustc, cargo, llvm-tools and the gnu and musl std of rust-toolchain.toml
  zig.json               Zig, from packaging/zig.env

Usage:
  flatpak-assemble.py --out DIR --version X.Y.Z --tarball tililix-X.Y.Z-src.tar.zst
      local source (CI, local builds): the tarball is copied into DIR.
  flatpak-assemble.py --out DIR --release vX.Y.Z --sums SHA256SUMS
      the published release asset: URL from the tag, sha256 from the release's
      SHA256SUMS file.
  --channel-toml FILE  use this Rust channel manifest instead of downloading
      https://static.rust-lang.org/dist/channel-rust-<channel>.toml (assembling needs
      the network for it; building does not).
DIR must not exist or must be empty. Standard library only.
"""

from __future__ import annotations

import argparse
import hashlib
import importlib.util
import json
import re
import shutil
import sys
from pathlib import Path


def _load(filename: str):
    """Import a sibling script by path (their names are not valid module names; run with -I)."""
    name = filename.replace("-", "_").removesuffix(".py")
    spec = importlib.util.spec_from_file_location(name, Path(__file__).resolve().with_name(filename))
    module = importlib.util.module_from_spec(spec)
    sys.modules[name] = module
    spec.loader.exec_module(module)
    return module


gen = _load("gen-flatpak-sources.py")

ROOT = Path(__file__).resolve().parents[1]
APP_ID = "bi.cono.tililix.Tililix"
REPO_URL = "https://github.com/Conobi/tililix"
VERSION_RE = re.compile(r"\d+\.\d+\.\d+")


class AssembleError(Exception):
    """The inputs cannot produce a valid manifest directory."""


def _sum_from(sums: str, name: str) -> str:
    """The sha256 listed for `name` in a `sha256sum` output, which must list it once."""
    found = [line.split() for line in sums.splitlines() if line.split()[1:] == [name]]
    if len(found) != 1 or not re.fullmatch(r"[0-9a-f]{64}", found[0][0]):
        raise AssembleError(f"SHA256SUMS does not list {name} exactly once")
    return found[0][0]


def _write(path: Path, entries: list[dict]) -> None:
    """Write a source list as canonical JSON."""
    path.write_text(gen.dump(entries), encoding="utf-8")


def assemble(
    out: Path,
    version: str,
    *,
    tarball: Path | None = None,
    sums: str | None = None,
    channel_toml: str | None = None,
    root: Path = ROOT,
) -> None:
    """Write the manifest directory into `out` (see the module docstring).

    `version` names the Tililix release only; the build reads it from the tarball.
    `channel_toml` is the Rust channel manifest text; None downloads it, which is the
    only network access. `root` is the repository whose pins are read.
    """
    if not VERSION_RE.fullmatch(version):
        raise AssembleError(f"version must be X.Y.Z, got {version!r}")
    if (tarball is None) == (sums is None):
        raise AssembleError("give either a tarball or a SHA256SUMS text")
    if out.exists() and (not out.is_dir() or any(out.iterdir())):
        raise AssembleError(f"{out} exists and is not empty")
    name = f"tililix-{version}-src.tar.zst"
    entry: dict = {"type": "archive", "archive-type": "tar-zst"}
    if tarball is not None:
        entry["path"] = name
        entry["sha256"] = hashlib.sha256(tarball.read_bytes()).hexdigest()
    else:
        entry["url"] = f"{REPO_URL}/releases/download/v{version}/{name}"
        entry["sha256"] = _sum_from(sums or "", name)
        entry["x-checker-data"] = {
            "type": "json",
            "url": "https://api.github.com/repos/Conobi/tililix/releases/latest",
            "version-query": '.tag_name | sub("^v"; "")',
            "url-query": '.assets[] | select(.name == "tililix-" + $version + "-src.tar.zst") | .browser_download_url',
            "is-main-source": True,
        }

    try:
        rust = gen.toolchain_channel(root / "rust-toolchain.toml")
        if channel_toml is None:
            channel_toml = gen.download(f"{gen.RUST_HOST}channel-rust-{rust}.toml").decode("utf-8")
        lists = {
            "rust.json": gen.rust_entries(channel_toml, rust),
            "zig.json": gen.zig_toolchain_entries((root / "packaging" / "zig.env").read_text(encoding="utf-8")),
            "cargo-sources.json": gen.cargo_entries(root / "Cargo.lock"),
            "zig-packages-vt.json": gen.zig_entries(root / "crates" / "tililix-vt" / "ghostty"),
        }
    except (gen.SourceError, OSError, UnicodeDecodeError, KeyError, ValueError) as exc:
        raise AssembleError(str(exc)) from exc

    out.mkdir(parents=True, exist_ok=True)
    shutil.copyfile(root / "packaging" / "flatpak" / f"{APP_ID}.yml", out / f"{APP_ID}.yml")
    for filename, entries in lists.items():
        _write(out / filename, entries)
    _write(out / "tililix-src.json", [entry])
    if tarball is not None:
        shutil.copyfile(tarball, out / name)


def main(argv: list[str] | None = None) -> int:
    """Entry point; exit 0 ok, 2 refused."""
    parser = argparse.ArgumentParser(description=__doc__.split("\n", 1)[0])
    parser.add_argument("--out", required=True, type=Path)
    parser.add_argument("--version")
    parser.add_argument("--tarball", type=Path)
    parser.add_argument("--release", help="vX.Y.Z")
    parser.add_argument("--sums", type=Path)
    parser.add_argument("--channel-toml", type=Path)
    args = parser.parse_args(argv)
    try:
        channel = args.channel_toml.read_text(encoding="utf-8") if args.channel_toml else None
        if args.release:
            if not args.sums or args.tarball or args.version:
                raise AssembleError("--release takes --sums only")
            if not re.fullmatch(r"v\d+\.\d+\.\d+", args.release):
                raise AssembleError(f"release must be vX.Y.Z, got {args.release!r}")
            assemble(args.out, args.release[1:], sums=args.sums.read_text(encoding="utf-8"), channel_toml=channel)
        else:
            if not args.tarball or not args.version or args.sums:
                raise AssembleError("local mode takes --tarball and --version")
            assemble(args.out, args.version, tarball=args.tarball, channel_toml=channel)
    except (AssembleError, OSError) as exc:
        print(f"flatpak-assemble: {exc}", file=sys.stderr)
        return 2
    print(f"flatpak-assemble: wrote {args.out}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
