"""notices.py: pins hold, output is deterministic and splits on form feeds, file is fresh."""

import json
import sys
import tomllib
from pathlib import Path

import pytest

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

import notices  # noqa: E402

ROOT = Path(__file__).resolve().parents[2]


def crate(name):
    return {"name": name, "version": "1.0.0", "repository": None,
            "source": "registry+x", "manifest_path": "/nonexistent/Cargo.toml"}


def licence(id_, text, *users):
    return {"name": id_, "id": id_, "text": text, "used_by": [{"crate": u} for u in users]}


def test_real_pins_match():
    manifest = tomllib.loads((ROOT / "data" / "licenses" / "third_party.toml").read_text(encoding="utf-8"))
    notices.validate_manifest(manifest)
    for lic in [manifest["tililix"]] + [x for c in manifest["component"] for x in c["license"]]:
        if lic["file"].startswith(notices.GHOSTTY) and not (ROOT / lic["file"]).exists():
            pytest.skip("Ghostty submodule not checked out")
        notices.pinned_text(ROOT, lic["file"], lic["sha256"])


def test_output_is_deterministic_and_split_by_form_feeds():
    a, b = crate("alpha"), crate("beta")
    manifest = {"tililix": {"file": "LICENSE", "sha256": notices.sha256_hex((ROOT / "LICENSE").read_bytes())},
                "component": [], "courtesy": {"text": "System libraries."}}
    first = {"licenses": [licence("MIT", "M", a, b), licence("ISC", "I", b)]}
    second = {"licenses": [licence("ISC", "I", b), licence("MIT", "M", b, a)]}
    out = notices.render(manifest, first, ROOT, "0" * 64, "1" * 40)
    assert out == notices.render(manifest, second, ROOT, "0" * 64, "1" * 40)
    titles = [c.strip().splitlines()[0] for c in out.split("\f")[1:]]
    assert titles == ["Tililix", "Licence: ISC (ISC)", "Licence: MIT (MIT)", "System libraries"]


def test_notices_file_is_fresh():
    if not (ROOT / notices.GHOSTTY / ".git").exists():
        pytest.skip("Ghostty submodule not checked out")
    assert notices.main(["--check"]) == 0
