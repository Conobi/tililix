#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.12"
# dependencies = []
# ///
"""Write THIRD-PARTY-NOTICES from cargo-about's JSON and data/licenses/third_party.toml.

The Rust crates linked into the binary come from a pinned `cargo about` run;
everything Cargo cannot see (libghostty-vt and its Zig dependencies, Rust std,
bundled fonts and icons, colour schemes) comes from data/licenses/third_party.toml, where
every licence file is pinned by SHA-256. The output is deterministic and its
header records the Cargo.lock hash and the Ghostty commit it was built from;
a test in tililix-gtk fails when either has moved.

Usage: scripts/notices.py [--check] [--from-json FILE]
  --check           write nothing; exit 1 when THIRD-PARTY-NOTICES is stale.
  --from-json FILE  read `cargo about generate --format json` output from FILE
                    instead of running cargo about.

Tools (installed once, `cargo install --locked`):
  cargo-about 0.9.3, cargo-deny 0.21.0 (deny.toml is the gate, about.toml the
  notice priorities; policy_mismatch() keeps their licence lists equal).

Translation catalogues: the LLM translation pipeline is given reference
translations from installed GNOME catalogues, some of them GPL, as term
suggestions only. Nothing is copied from them, so they produce no notice
here; revisit this if verbatim reuse of long strings ever starts.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import re
import subprocess
import sys
import textwrap
import tomllib
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
OUTPUT = "THIRD-PARTY-NOTICES"
MANIFEST = "data/licenses/third_party.toml"
GHOSTTY = "crates/tililix-vt/ghostty"
# The crate whose dependency graph is the binary's.
ABOUT_MANIFEST = "crates/tililix-gtk/Cargo.toml"
CARGO_ABOUT_VERSION = "0.9.3"
SECTIONS = ("built-in", "assets")
WIDTH = 76
COMMIT = re.compile(r"[0-9a-f]{40}")


class NoticeError(Exception):
    """A pin, policy or tool problem that must stop generation; the message says what to do."""


def sha256_hex(data: bytes) -> str:
    """Lower-case hex SHA-256, the format used by every pin and header."""
    return hashlib.sha256(data).hexdigest()


def pinned_text(root: Path, rel: str, sha256: str) -> str:
    """Text of `rel` (inside `root`) once its SHA-256 matches the pin.

    A mismatch means upstream changed the licence or the copy was edited:
    read the new text, then update the pin deliberately. A BOM and CRLF line
    endings are dropped so the output is identical on every machine.
    """
    path = (root / rel).resolve()
    if not path.is_relative_to(root.resolve()):
        raise NoticeError(f"{rel}: outside the repository")
    try:
        data = path.read_bytes()
    except OSError as err:
        raise NoticeError(f"{rel}: cannot read it ({err.strerror})") from err
    actual = sha256_hex(data)
    if actual != sha256:
        raise NoticeError(f"{rel}: SHA-256 is {actual}, {MANIFEST} pins {sha256}")
    return data.decode("utf-8-sig").replace("\r\n", "\n").strip("\n")


def validate_manifest(manifest: dict) -> None:
    """Reject a manifest with missing keys, unknown sections or duplicate ids."""
    sections = set(SECTIONS)
    seen: set[str] = set()
    for key in ("tililix", "courtesy"):
        if key not in manifest:
            raise NoticeError(f"{MANIFEST}: no [{key}] table")
    for comp in manifest.get("component", []):
        label = comp.get("id", "?")
        for key in ("id", "name", "section", "spdx", "source", "license"):
            if key not in comp:
                raise NoticeError(f"{MANIFEST}: component {label} has no `{key}`")
        if comp["section"] not in sections:
            raise NoticeError(f"{MANIFEST}: component {label}: unknown section {comp['section']!r}")
        if label in seen:
            raise NoticeError(f"{MANIFEST}: duplicate component id {label}")
        seen.add(label)
        for lic in comp["license"]:
            for key in ("file", "sha256"):
                if key not in lic:
                    raise NoticeError(f"{MANIFEST}: component {label}: a licence has no `{key}`")


def section(*lines: str) -> str:
    """One notices section: a form-feed line (the dialog splits on it), then the lines."""
    return "\f\n" + "\n".join(lines)


def render_component(root: Path, comp: dict) -> str:
    """One manifest component: its facts, an optional note, then every licence text verbatim."""
    out = [comp["name"], "-" * min(len(comp["name"]), WIDTH), f"Source:  {comp['source']}"]
    if comp.get("version"):
        out.append(f"Version: {comp['version']}")
    out.append(f"Licence: {comp['spdx']}")
    out += [f"Used in: {place}" for place in comp.get("used_in", [])]
    if comp.get("note"):
        out += ["", textwrap.fill(comp["note"], WIDTH)]
    for lic in comp["license"]:
        out.append("")
        if lic.get("title"):
            out += [f"[{lic['title']}]", ""]
        out.append(pinned_text(root, lic["file"], lic["sha256"]))
    return "\n".join(out)


def crate_url(pkg: dict) -> str:
    """Where to find a crate's source: its repository, else its crates.io page."""
    return pkg.get("repository") or f"https://crates.io/crates/{pkg['name']}/{pkg['version']}"


def check_apache_notices(data: dict) -> None:
    """Refuse a NOTICE file in a crate whose Apache-2.0 text is shipped.

    Apache-2.0 section 4(d) would then require reproducing it, and nothing in
    this pipeline does. No crate has one today (all dual-licensed ones resolve
    to MIT), so this only fires when that changes.
    """
    for lic in data["licenses"]:
        if lic["id"] != "Apache-2.0":
            continue
        for use in lic["used_by"]:
            pkg = use["crate"]
            if not pkg.get("source"):
                continue
            for found in sorted(Path(pkg["manifest_path"]).parent.glob("NOTICE*")):
                raise NoticeError(
                    f"{pkg['name']} {pkg['version']} ships {found.name} under Apache-2.0: "
                    f"reproduce it in {MANIFEST} before shipping"
                )


def render_crates(data: dict) -> list[str]:
    """One section per licence text of the Rust crates, sorted.

    Workspace members (`source` null) are not third-party and are skipped.
    Licence texts with CRLF line endings are normalised to LF, so the file
    round-trips through text-mode reads (`--check`).
    """
    blocks: list[str] = []
    for lic in sorted(data["licenses"], key=lambda entry: (entry["id"], entry["text"])):
        users = sorted({
            (u["crate"]["name"], u["crate"]["version"], crate_url(u["crate"]))
            for u in lic["used_by"] if u["crate"].get("source")
        })
        if not users:
            continue
        block = [f"Licence: {lic['name']} ({lic['id']})", "Used by:"]
        block += [f"  {name} {version} - {url}" for name, version, url in users]
        if lic["id"] == "MPL-2.0":
            block += ["", textwrap.fill(
                "These crates are used unmodified. Their source code is available at the "
                "URLs above and from crates.io (MPL-2.0 section 3.2).", WIDTH)]
        block += ["", lic["text"].replace("\r\n", "\n").replace("\r", "\n").strip("\n")]
        blocks.append(section(*block))
    return blocks


def header(lock_sha: str, ghostty: str) -> str:
    """Title and the two values the stale-notices test compares with the tree."""
    return "\n".join([
        "Tililix third-party notices",
        "=" * 27,
        "",
        "Tililix is released under the MIT licence (first section). It is built from",
        "the components below, each under its own licence. This file is generated by",
        "scripts/notices.py: do not edit it by hand.",
        "",
        f"Cargo.lock SHA-256: {lock_sha}",
        f"Ghostty commit: {ghostty}",
    ])


def render(manifest: dict, data: dict, root: Path, lock_sha: str, ghostty: str) -> str:
    """The whole notices file; deterministic for equal inputs."""
    validate_manifest(manifest)
    check_apache_notices(data)
    own = manifest["tililix"]
    parts = [header(lock_sha, ghostty), section("Tililix", "", pinned_text(root, own["file"], own["sha256"]))]
    for key in SECTIONS:
        parts += [section(render_component(root, c)) for c in manifest.get("component", []) if c["section"] == key]
    parts += render_crates(data)
    parts.append(section("System libraries", "", textwrap.fill(manifest["courtesy"]["text"], WIDTH)))
    return "\n\n".join(parts) + "\n"


def cargo_lock_sha256(root: Path) -> str:
    """SHA-256 of the raw Cargo.lock bytes."""
    try:
        return sha256_hex((root / "Cargo.lock").read_bytes())
    except OSError as err:
        raise NoticeError(f"Cargo.lock: cannot read it ({err.strerror})") from err


def git(root: Path, *args: str) -> str | None:
    """Stdout of `git -C root args`; None when git fails or is missing."""
    try:
        done = subprocess.run(["git", "-C", str(root), *args], capture_output=True, text=True)
    except OSError:
        return None
    return done.stdout.strip() if done.returncode == 0 else None


def ghostty_commit(root: Path) -> str:
    """Ghostty commit being built: the submodule's HEAD, else the gitlink in the index.

    An uninitialised submodule is an empty directory inside the superproject,
    where `git rev-parse HEAD` would name the superproject's own commit, so
    the checkout is only trusted when it has its own `.git`.
    """
    sub = root / GHOSTTY
    if (sub / ".git").exists():
        commit = git(sub, "rev-parse", "HEAD")
    else:
        fields = (git(root, "ls-files", "-s", "--", GHOSTTY) or "").split()
        commit = fields[1] if len(fields) > 1 and fields[0] == "160000" else None
    if commit is None or not COMMIT.fullmatch(commit):
        raise NoticeError(f"cannot read the Ghostty commit of {GHOSTTY}; run: git submodule update --init")
    return commit


def policy_mismatch(about_toml: str, deny_toml: str) -> list[str]:
    """Licences listed in only one of about.toml `accepted` and deny.toml `allow` + exceptions."""
    accepted = set(tomllib.loads(about_toml)["accepted"])
    deny = tomllib.loads(deny_toml)["licenses"]
    allowed = set(deny["allow"])
    for exception in deny.get("exceptions", []):
        allowed |= set(exception["allow"])
    return sorted(accepted ^ allowed)


def run_cargo_about(root: Path) -> dict:
    """Run the pinned cargo-about over the binary's crates and parse its JSON."""
    try:
        version = subprocess.run(["cargo", "about", "--version"], capture_output=True, text=True)
    except OSError as err:
        raise NoticeError(f"cannot run cargo ({err.strerror})") from err
    if version.returncode != 0 or not re.search(
            rf"(?<![\d.]){re.escape(CARGO_ABOUT_VERSION)}(?![\d.])", version.stdout):
        raise NoticeError(
            f"cargo-about {CARGO_ABOUT_VERSION} is required; install it with: "
            f"cargo install --locked cargo-about --version {CARGO_ABOUT_VERSION}")
    done = subprocess.run(
        ["cargo", "about", "generate", "--frozen", "--fail", "--format", "json",
         "-c", "about.toml", "-m", ABOUT_MANIFEST],
        cwd=root, capture_output=True, text=True)
    if done.returncode != 0:
        raise NoticeError(f"cargo about failed (try `cargo fetch --locked` first):\n{done.stderr.strip()}")
    return json.loads(done.stdout)


def generate(root: Path, from_json: str | None) -> str:
    """Notices text for the tree at `root`."""
    manifest = tomllib.loads((root / MANIFEST).read_text(encoding="utf-8"))
    mismatch = policy_mismatch((root / "about.toml").read_text(encoding="utf-8"),
                               (root / "deny.toml").read_text(encoding="utf-8"))
    if mismatch:
        raise NoticeError("about.toml `accepted` and deny.toml `allow` + exceptions differ: "
                          + ", ".join(mismatch))
    data = json.loads(Path(from_json).read_text(encoding="utf-8")) if from_json else run_cargo_about(root)
    return render(manifest, data, root, cargo_lock_sha256(root), ghostty_commit(root))


def main(argv: list[str] | None = None) -> int:
    """CLI entry point; exit status 0 ok, 1 stale (--check), 2 cannot generate."""
    parser = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    parser.add_argument("--check", action="store_true")
    parser.add_argument("--from-json", metavar="FILE")
    args = parser.parse_args(argv)
    try:
        text = generate(ROOT, args.from_json)
    except NoticeError as err:
        print(f"notices: {err}", file=sys.stderr)
        return 2
    target = ROOT / OUTPUT
    if args.check:
        if not target.exists() or target.read_text(encoding="utf-8") != text:
            print(f"notices: {OUTPUT} is stale; run scripts/notices.py", file=sys.stderr)
            return 1
        return 0
    target.write_text(text, encoding="utf-8", newline="\n")
    return 0


if __name__ == "__main__":
    sys.exit(main())
