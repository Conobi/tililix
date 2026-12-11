"""wrangler output parsing and the one-time Worker creation script, both offline."""

import json
import subprocess
import sys
from pathlib import Path

import pytest

REPO = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(REPO))
import wrangler_output as wo  # noqa: E402

ID = "0123abcd-4567-89ab-cdef-0123456789ab"


def write(tmp_path, *entries):
    path = tmp_path / "out.json"
    path.write_text("".join(json.dumps(e) + "\n" for e in entries))
    return path


def test_version_id_reads_the_upload_entry(tmp_path):
    path = write(tmp_path, {"type": "wrangler-session"}, {"type": "version-upload", "version_id": ID})
    assert wo.version_id(path) == ID


@pytest.mark.parametrize("entries", [
    [],
    [{"type": "version-upload", "version_id": ID}, {"type": "version-upload", "version_id": ID}],
    [{"type": "version-upload", "version_id": "x; rm -rf /"}],
    [{"type": "version-upload"}],
    [{"type": "deploy", "version_id": ID}],
])
def test_version_id_refuses_anything_but_one_valid_entry(tmp_path, entries):
    with pytest.raises(ValueError):
        wo.version_id(write(tmp_path, *entries))


def test_version_id_cli_fails_on_garbage(tmp_path):
    bad = tmp_path / "bad.json"
    bad.write_text("not json\n")
    r = subprocess.run([sys.executable, "-I", str(REPO / "wrangler_output.py"), str(bad)], capture_output=True, text=True)
    assert r.returncode == 1 and r.stdout == ""


def check(directory):
    return subprocess.run(["bash", str(REPO / "create-worker.sh"), "--check", str(directory)],
                          capture_output=True, text=True)


def test_placeholder_without_indexes_is_accepted(tmp_path):
    (tmp_path / "placeholder.txt").write_text("nothing yet\n")
    assert check(tmp_path).returncode == 0


@pytest.mark.parametrize("name", [
    "deb/dists/stable/InRelease", "rpm/x86_64/repodata/repomd.xml", "deb/dists/stable/main/binary-amd64/Packages.xz",
    "rpm/x86_64/tililix-1.0.0-1.x86_64.rpm", "gpg.key",
])
def test_placeholder_with_repository_files_is_refused(tmp_path, name):
    target = tmp_path / name
    target.parent.mkdir(parents=True, exist_ok=True)
    target.write_text("x")
    r = check(tmp_path)
    assert r.returncode == 1 and "no repository files" in r.stderr


def decide(*args):
    return subprocess.run(["bash", str(REPO / "create-worker.sh"), *args], capture_output=True, text=True)


@pytest.mark.parametrize("outcomes", [
    ["404", "404", "404", "404"],
    ["nxdomain", "nxdomain", "nxdomain", "nxdomain"],
    ["522", "404", "nxdomain", "522"],
])
def test_probes_that_show_no_repository_are_accepted(outcomes):
    assert decide("--decide-probes", *outcomes).returncode == 0


@pytest.mark.parametrize("outcomes", [
    ["200", "404", "404", "404"],
    ["404", "404", "404", "503"],
    ["404", "error", "404", "404"],
    ["404", "403", "404", "404"],
    ["404", "404", "404", "301"],
    ["404", "404", "404", ""],
])
def test_any_other_probe_outcome_is_refused(outcomes):
    r = decide("--decide-probes", *outcomes)
    assert r.returncode == 1 and "refusing" in r.stderr


def test_a_worker_with_a_deployment_is_refused():
    r = decide("--decide-worker", "0", '{"versions": []}')
    assert r.returncode == 1 and "already has a deployment" in r.stderr


def test_only_the_not_found_code_proves_the_worker_absent():
    assert decide("--decide-worker", "1", "This Worker does not exist on your account. [code: 10007]").returncode == 0
    for text in ["Authentication error [code: 10000]", "fetch failed", ""]:
        r = decide("--decide-worker", "1", text)
        assert r.returncode == 1 and "cannot tell" in r.stderr
