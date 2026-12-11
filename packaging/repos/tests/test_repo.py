"""Tests for the repository builder; run inside the builder image (see build-tree.sh)."""

import os
import shutil
import subprocess
import sys
from pathlib import Path

import pytest

REPO = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(REPO))
import tililix_repo as tr  # noqa: E402

GOOD_HASH = "a" * 64


def run(*cmd, **kw):
    return subprocess.run(cmd, capture_output=True, text=True, **kw)


def make_keys(base):
    d = base / "k"
    r = run("sh", str(REPO / "tests/make-test-key.sh"), str(d))
    assert r.returncode == 0, r.stderr
    return {"dir": d, "fpr": r.stdout.strip()}


@pytest.fixture(scope="session")
def keys(tmp_path_factory):
    return make_keys(tmp_path_factory.mktemp("keys1"))


@pytest.fixture(scope="session")
def other_keys(tmp_path_factory):
    return make_keys(tmp_path_factory.mktemp("keys2"))


def fake_assets(base, version):
    out = base / f"assets-{version}"
    r = run("sh", str(REPO / "tests/make-fake-packages.sh"), version, str(out))
    assert r.returncode == 0, r.stderr
    return out


def test_http_get_refuses_plain_http():
    with pytest.raises(tr.RepoError, match="https only"):
        tr.http_get("http://example.com/x")


def test_http_get_absent_file_is_none(tmp_path):
    assert tr.http_get(f"file://{tmp_path}/nope") is None


def test_http_get_names_itself_instead_of_python_urllib():
    import http.server
    import threading

    seen = []

    class Handler(http.server.BaseHTTPRequestHandler):
        def do_GET(self):
            seen.append(self.headers.get("User-Agent"))
            self.send_response(200)
            self.send_header("Content-Length", "2")
            self.end_headers()
            self.wfile.write(b"ok")

        def log_message(self, *args):
            pass

    server = http.server.HTTPServer(("127.0.0.1", 0), Handler)
    threading.Thread(target=server.handle_request, daemon=True).start()
    try:
        assert tr.http_get(f"http://127.0.0.1:{server.server_port}/x") == b"ok"
    finally:
        server.server_close()
    assert seen == [tr.USER_AGENT]
    assert "urllib" not in seen[0].lower()


def test_parse_release_reads_the_sha256_section():
    text = f"Suite: stable\nMD5Sum:\n {'b' * 32} 1 x\nSHA256:\n {GOOD_HASH} 12 main/binary-amd64/Packages\nSHA512:\n {'c' * 128} 1 y\n"
    assert tr.parse_release(text) == {"main/binary-amd64/Packages": (GOOD_HASH, 12)}


def test_parse_release_rejects_a_malformed_line():
    with pytest.raises(tr.RepoError, match="malformed"):
        tr.parse_release("SHA256:\n nothex 12 main/binary-amd64/Packages\n")


@pytest.mark.parametrize("name", [
    "pool/main/t/tililix/../../../../etc/passwd",
    "/etc/passwd",
    "pool/main/t/tililix/tililix_1.0.0_riscv.deb",
    "pool/main/t/tililix/evil_1.0.0_amd64.deb",
])
def test_parse_packages_rejects_unexpected_filenames(name):
    stanza = f"Package: tililix\nFilename: {name}\nSize: 5\nSHA256: {GOOD_HASH}\n"
    with pytest.raises(tr.RepoError, match="unexpected package"):
        tr.parse_packages(stanza)


def test_parse_packages_returns_filename_hash_size():
    name = "pool/main/t/tililix/tililix_1.0.0_amd64.deb"
    stanza = f"Package: tililix\nFilename: {name}\nSize: 5\nSHA256: {GOOD_HASH}\n\n"
    assert tr.parse_packages(stanza) == [(name, GOOD_HASH, 5)]


def test_keyring_accepts_its_key_and_rejects_another(tmp_path, keys, other_keys):
    sample = tmp_path / "Release"
    sample.write_text("Suite: stable\n")
    env = {**os.environ, "GNUPGHOME": str(tmp_path / "h")}
    (tmp_path / "h").mkdir(mode=0o700)
    subprocess.run(["gpg", "--batch", "--pinentry-mode", "loopback", "--passphrase-file", str(keys["dir"] / "pass"),
                    "--import", str(keys["dir"] / "key.asc")], env=env, capture_output=True, check=True)
    subprocess.run(["gpg", "--batch", "--pinentry-mode", "loopback", "--passphrase-file", str(keys["dir"] / "pass"),
                    "--digest-algo", "SHA512", "--clearsign", "-o", str(tmp_path / "InRelease"), str(sample)],
                   env=env, capture_output=True, check=True)
    signed = (tmp_path / "InRelease").read_bytes()
    assert "Suite: stable" in tr.Keyring(keys["dir"] / "pub.asc").verify_clearsigned(signed)
    with pytest.raises(tr.RepoError, match="signature check failed"):
        tr.Keyring(other_keys["dir"] / "pub.asc").verify_clearsigned(signed)
    with pytest.raises(tr.RepoError, match="signature check failed"):
        tr.Keyring(keys["dir"] / "pub.asc").verify_clearsigned(signed.replace(b"stable", b"stablf"))


def test_add_assets_places_all_four_packages(tmp_path):
    assets = fake_assets(tmp_path, "1.0.0")
    tree = tmp_path / "tree"
    new = tr.add_assets(tree, assets, "1.0.0")
    assert (tree / "deb/pool/main/t/tililix/tililix_1.0.0_amd64.deb").is_file()
    assert (tree / "deb/pool/main/t/tililix/tililix_1.0.0_arm64.deb").is_file()
    assert sorted(p.name for p in new) == ["tililix-1.0.0-1.aarch64.rpm", "tililix-1.0.0-1.x86_64.rpm"]
    assert (tree / "rpm/x86_64/tililix-1.0.0-1.x86_64.rpm").is_file()


def test_add_assets_is_idempotent_and_skips_a_known_rpm(tmp_path):
    assets = fake_assets(tmp_path, "1.0.0")
    tree = tmp_path / "tree"
    tr.add_assets(tree, assets, "1.0.0")
    assert tr.add_assets(tree, assets, "1.0.0") == []


def test_add_assets_refuses_a_missing_asset(tmp_path):
    assets = fake_assets(tmp_path, "1.0.0")
    (assets / "tililix_1.0.0_arm64.deb").unlink()
    with pytest.raises(tr.RepoError, match="is missing"):
        tr.add_assets(tmp_path / "tree", assets, "1.0.0")


def test_add_assets_refuses_a_package_of_another_version(tmp_path):
    assets = fake_assets(tmp_path, "1.0.0")
    other = fake_assets(tmp_path, "1.0.1")
    shutil.copy(other / "tililix_1.0.1_amd64.deb", assets / "tililix_1.0.0_amd64.deb")
    with pytest.raises(tr.RepoError, match="declares"):
        tr.add_assets(tmp_path / "tree", assets, "1.0.0")


def test_add_assets_refuses_to_replace_a_published_deb(tmp_path):
    assets = fake_assets(tmp_path, "1.0.0")
    tree = tmp_path / "tree"
    tr.add_assets(tree, assets, "1.0.0")
    pooled = tree / "deb/pool/main/t/tililix/tililix_1.0.0_amd64.deb"
    pooled.write_bytes(pooled.read_bytes() + b"x")
    with pytest.raises(tr.RepoError, match="already published with different content"):
        tr.add_assets(tree, assets, "1.0.0")


def test_test_key_has_the_production_layout(keys):
    out = run("gpg", "--show-keys", "--with-colons", str(keys["dir"] / "pub.asc")).stdout
    rows = [line.split(":") for line in out.splitlines() if line.startswith(("pub:", "sub:"))]
    assert [(r[0], r[3], "".join(c for c in r[11] if c.islower())) for r in rows] == [("pub", "22", "c"), ("sub", "22", "s")]
    assert all(r[6] == "" for r in rows)  # no expiry


def test_signing_subkey_matches_the_primary(tmp_path, keys):
    home = tmp_path / "h"
    home.mkdir(mode=0o700)
    env = {**os.environ, "GNUPGHOME": str(home)}
    subprocess.run(["gpg", "--batch", "--pinentry-mode", "loopback", "--passphrase-file", str(keys["dir"] / "pass"),
                    "--import", str(keys["dir"] / "key.asc")], env=env, capture_output=True, check=True)
    old = os.environ.get("GNUPGHOME")
    os.environ["GNUPGHOME"] = str(home)
    try:
        sub = tr.signing_subkey(keys["fpr"])
        assert len(sub) == 40 and sub != keys["fpr"]
        with pytest.raises(tr.RepoError, match="expected"):
            tr.signing_subkey("0" * 40)
    finally:
        if old is None:
            del os.environ["GNUPGHOME"]
        else:
            os.environ["GNUPGHOME"] = old


def build(tmp_path, keys, assets, version, base, *, allow_empty=False, primary=None, out=None, resign=False,
          catchup=None):
    out = out or tmp_path / "out"
    env = {
        **os.environ,
        "REPO_DIR": str(REPO), "ASSETS_DIR": str(assets), "OUT_DIR": str(out),
        "SECRETS_DIR": str(keys["dir"]), "TILILIX_PUBKEY": str(keys["dir"] / "pub.asc"),
        "TILILIX_VERSION": version, "TILILIX_PRIMARY_FPR": primary or keys["fpr"],
        "TILILIX_BASE_URL": base, "TILILIX_ALLOW_EMPTY": "1" if allow_empty else "0",
        "TILILIX_RESIGN_ALL": "1" if resign else "0",
        "TILILIX_CATCHUP_DIR": str(catchup or tmp_path / "no-catchup"),
    }
    return subprocess.run(["sh", str(REPO / "build-tree.sh")], env=env, capture_output=True, text=True)


@pytest.fixture
def first(tmp_path, keys):
    """A tree for 1.0.0 built from nothing (the first publish)."""
    out = tmp_path / "out1"
    r = build(tmp_path, keys, fake_assets(tmp_path, "1.0.0"), "1.0.0", "file:///nonexistent",
              allow_empty=True, out=out)
    assert r.returncode == 0, r.stdout + r.stderr
    return out


def test_first_publish_layout_and_signatures(first, keys):
    suite = first / "deb/dists/stable"
    ring = tr.Keyring(keys["dir"] / "pub.asc")
    release = ring.verify_clearsigned((suite / "InRelease").read_bytes())
    assert "Acquire-By-Hash: yes" in release and "Architectures: amd64 arm64" in release
    ring.verify_detached((suite / "Release").read_bytes(), (suite / "Release.gpg").read_bytes())
    for arch in ("amd64", "arm64"):
        for name in ("Packages", "Packages.gz", "Packages.xz"):
            data = (suite / f"main/binary-{arch}/{name}").read_bytes()
            assert (suite / f"main/binary-{arch}/by-hash/SHA256/{tr.hashlib.sha256(data).hexdigest()}").is_file()
    for arch in ("x86_64", "aarch64"):
        repodata = first / f"rpm/{arch}/repodata"
        ring.verify_detached((repodata / "repomd.xml").read_bytes(), (repodata / "repomd.xml.asc").read_bytes())
    assert (first / "gpg.key").read_bytes() == (keys["dir"] / "pub.asc").read_bytes()
    assert (first / "tililix.repo").is_file() and (first / "tililix.sources").is_file()
    assert (first / "_headers").is_file() and (first / "_redirects").is_file()
    assert not (first / "deb/dists/stable/by-hash").exists()


def test_second_publish_keeps_every_version_byte_stable(first, keys, tmp_path):
    out2 = tmp_path / "out2"
    r = build(tmp_path, keys, fake_assets(tmp_path, "1.1.0"), "1.1.0", f"file://{first}", out=out2)
    assert r.returncode == 0, r.stdout + r.stderr
    for old in ("deb/pool/main/t/tililix/tililix_1.0.0_amd64.deb", "rpm/x86_64/tililix-1.0.0-1.x86_64.rpm"):
        assert (out2 / old).read_bytes() == (first / old).read_bytes()
    packages = (out2 / "deb/dists/stable/main/binary-amd64/Packages").read_text()
    assert "tililix_1.0.0_amd64.deb" in packages and "tililix_1.1.0_amd64.deb" in packages
    old_index = (first / "deb/dists/stable/main/binary-amd64/Packages.xz").read_bytes()
    old_hash = tr.hashlib.sha256(old_index).hexdigest()
    assert (out2 / f"deb/dists/stable/main/binary-amd64/by-hash/SHA256/{old_hash}").is_file()


def test_missing_live_state_is_refused_unless_first_publish(tmp_path, keys):
    r = build(tmp_path, keys, fake_assets(tmp_path, "1.0.0"), "1.0.0", "file:///nonexistent")
    assert r.returncode != 0 and "the live InRelease is absent" in r.stderr


def tamper_inrelease(root):
    p = root / "deb/dists/stable/InRelease"
    p.write_bytes(p.read_bytes().replace(b"Suite: stable", b"Suite: stablf"))


def tamper_deb(root):
    p = root / "deb/pool/main/t/tililix/tililix_1.0.0_amd64.deb"
    p.write_bytes(p.read_bytes() + b"x")


def tamper_rpm(root):
    p = root / "rpm/x86_64/tililix-1.0.0-1.x86_64.rpm"
    p.write_bytes(p.read_bytes() + b"x")


def drop_rpm_signature(root):
    (root / "rpm/x86_64/repodata/repomd.xml.asc").unlink()


def edit_repomd(root):
    p = root / "rpm/x86_64/repodata/repomd.xml"
    p.write_bytes(p.read_bytes().replace(b"<revision>", b"<revision>9"))


@pytest.mark.parametrize("tamper,message", [
    (tamper_inrelease, "signature check failed"),
    (tamper_deb, "does not match its signed checksum"),
    (tamper_rpm, "does not match its signed checksum"),
    (drop_rpm_signature, "repomd.xml.asc is absent"),
    (edit_repomd, "signature check failed"),
])
def test_tampered_live_state_is_refused(first, keys, tmp_path, tamper, message):
    bad = tmp_path / "bad"
    shutil.copytree(first, bad)
    tamper(bad)
    r = build(tmp_path, keys, fake_assets(tmp_path, "1.1.0"), "1.1.0", f"file://{bad}", out=tmp_path / "out2")
    assert r.returncode != 0 and message in r.stderr, r.stderr


def test_state_signed_by_another_key_is_refused(first, other_keys, tmp_path):
    r = build(tmp_path, other_keys, fake_assets(tmp_path, "1.1.0"), "1.1.0", f"file://{first}",
              out=tmp_path / "out2")
    assert r.returncode != 0 and "signature check failed" in r.stderr


def test_wrong_primary_fingerprint_is_refused(tmp_path, keys):
    r = build(tmp_path, keys, fake_assets(tmp_path, "1.0.0"), "1.0.0", "file:///nonexistent",
              allow_empty=True, primary="0" * 40)
    assert r.returncode != 0 and "expected" in r.stderr


def test_resign_all_keeps_the_rpms_verifiable(first, keys, tmp_path):
    out2 = tmp_path / "out2"
    r = build(tmp_path, keys, fake_assets(tmp_path, "1.1.0"), "1.1.0", f"file://{first}",
              out=out2, resign=True)
    assert r.returncode == 0, r.stdout + r.stderr


def release_dir(base, version, *, drop=()):
    """A catch-up directory entry: the fake packages of one older release, minus any file in ``drop``."""
    assets = fake_assets(base, version)
    for name in drop:
        (assets / name.format(v=version)).unlink()
    return assets


def test_add_assets_tolerates_a_release_without_an_architecture_when_partial(tmp_path):
    assets = release_dir(tmp_path, "1.0.0", drop=["tililix_{v}_arm64.deb", "tililix-{v}-1.aarch64.rpm"])
    with pytest.raises(tr.RepoError, match="is missing"):
        tr.add_assets(tmp_path / "strict", assets, "1.0.0")
    new = tr.add_assets(tmp_path / "tree", assets, "1.0.0", partial=True)
    assert [p.name for p in new] == ["tililix-1.0.0-1.x86_64.rpm"]
    assert not (tmp_path / "tree/deb/pool/main/t/tililix/tililix_1.0.0_arm64.deb").exists()


def test_add_assets_partial_refuses_an_empty_release(tmp_path):
    (tmp_path / "empty").mkdir()
    with pytest.raises(tr.RepoError, match="no package"):
        tr.add_assets(tmp_path / "tree", tmp_path / "empty", "1.0.0", partial=True)


def test_catch_up_adds_a_published_release_the_live_tree_lacks(tmp_path, keys):
    """Live tree holds only 1.1.0 (the 1.0.0 publish was cancelled); 1.2.0 must bring 1.0.0 back too."""
    live = tmp_path / "live"
    r = build(tmp_path, keys, fake_assets(tmp_path, "1.1.0"), "1.1.0", "file:///nonexistent",
              allow_empty=True, out=live)
    assert r.returncode == 0, r.stderr
    catch = tmp_path / "catchup"
    old = release_dir(tmp_path, "1.0.0", drop=["tililix_{v}_arm64.deb", "tililix-{v}-1.aarch64.rpm"])
    shutil.copytree(old, catch / "1.0.0")
    out = tmp_path / "out"
    r = build(tmp_path, keys, fake_assets(tmp_path, "1.2.0"), "1.2.0", f"file://{live}", out=out, catchup=catch)
    assert r.returncode == 0, r.stdout + r.stderr
    packages = (out / "deb/dists/stable/main/binary-amd64/Packages").read_text()
    for version in ("1.0.0", "1.1.0", "1.2.0"):
        assert f"tililix_{version}_amd64.deb" in packages
    assert not (out / "rpm/aarch64/tililix-1.0.0-1.aarch64.rpm").exists()
    assert (out / "rpm/x86_64/tililix-1.0.0-1.x86_64.rpm").is_file()


def test_catch_up_refuses_a_directory_that_is_not_a_version(tmp_path, keys):
    catch = tmp_path / "catchup"
    shutil.copytree(release_dir(tmp_path, "1.0.1"), catch / "not-a-version")
    r = build(tmp_path, keys, fake_assets(tmp_path, "1.2.0"), "1.2.0", "file:///nonexistent", allow_empty=True,
              catchup=catch)
    assert r.returncode != 0 and "not X.Y.Z" in r.stderr


def run_cli(*args):
    return subprocess.run([sys.executable, "-I", str(REPO / "tililix_repo.py"), *args], capture_output=True, text=True)


def test_missing_lists_versions_the_live_tree_lacks(first, keys):
    r = run_cli("missing", "--base", f"file://{first}", "--key", str(keys["dir"] / "pub.asc"),
                "--versions", "1.0.0", "1.1.0", "0.9.0")
    assert r.returncode == 0, r.stderr
    assert r.stdout.split() == ["1.1.0", "0.9.0"]


def test_missing_on_an_empty_start_lists_everything_only_when_allowed(tmp_path, keys):
    args = ["missing", "--base", "file:///nonexistent", "--key", str(keys["dir"] / "pub.asc"),
            "--versions", "1.0.0", "1.1.0"]
    refused = run_cli(*args)
    assert refused.returncode != 0 and "the live InRelease is absent" in refused.stderr
    allowed = run_cli(*args, "--allow-empty")
    assert allowed.returncode == 0 and allowed.stdout.split() == ["1.0.0", "1.1.0"]
    assert "WARNING" in allowed.stderr


def test_allow_empty_refuses_a_half_empty_live_site(first, keys, tmp_path):
    """An empty start means both the apt and the dnf side are absent: one side alive is a broken site."""
    half = tmp_path / "half"
    shutil.copytree(first, half)
    shutil.rmtree(half / "rpm/x86_64/repodata")
    r = build(tmp_path, keys, fake_assets(tmp_path, "1.1.0"), "1.1.0", f"file://{half}",
              allow_empty=True, out=tmp_path / "out2")
    assert r.returncode != 0 and "only part" in r.stderr, r.stderr


def test_allow_empty_refuses_a_server_error(tmp_path, keys):
    import http.server
    import threading

    class Broken(http.server.BaseHTTPRequestHandler):
        def do_GET(self):
            self.send_error(503)

        def log_message(self, *args):
            pass

    server = http.server.HTTPServer(("127.0.0.1", 0), Broken)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    try:
        r = build(tmp_path, keys, fake_assets(tmp_path, "1.0.0"), "1.0.0",
                  f"http://127.0.0.1:{server.server_address[1]}", allow_empty=True)
    finally:
        server.shutdown()
    assert r.returncode != 0 and "HTTP 503" in r.stderr


def test_allow_empty_on_a_healthy_site_still_keeps_every_version(first, keys, tmp_path):
    out2 = tmp_path / "out2"
    r = build(tmp_path, keys, fake_assets(tmp_path, "1.1.0"), "1.1.0", f"file://{first}",
              allow_empty=True, out=out2)
    assert r.returncode == 0, r.stderr
    assert "tililix_1.0.0_amd64.deb" in (out2 / "deb/dists/stable/main/binary-amd64/Packages").read_text()


def test_check_refuses_a_served_key_that_is_not_the_committed_one(first, keys, other_keys):
    bad = first / "gpg.key"
    bad.write_bytes((other_keys["dir"] / "pub.asc").read_bytes())
    r = run_cli("check", "--tree", str(first / "tililix"), "--key", str(keys["dir"] / "pub.asc"),
                "--expect-version", "1.0.0")
    assert r.returncode != 0 and "gpg.key" in r.stderr


def test_check_refuses_a_bad_release_gpg(first, keys):
    sig = first / "deb/dists/stable/Release.gpg"
    sig.write_bytes(sig.read_bytes().replace(b"=", b"+", 1) if b"=" in sig.read_bytes() else sig.read_bytes() + b"x")
    r = run_cli("check", "--tree", str(first / "tililix"), "--key", str(keys["dir"] / "pub.asc"),
                "--expect-version", "1.0.0")
    assert r.returncode != 0


def test_missing_reports_a_release_live_on_one_architecture_only(tmp_path, keys):
    """1.0.0 is live for amd64 only (it had no arm64 build then); with arm64 now available both end up served."""
    live = tmp_path / "live"
    catch = tmp_path / "c1"
    full = fake_assets(tmp_path, "1.0.0")
    shutil.copytree(full, catch / "1.0.0")
    (catch / "1.0.0/tililix_1.0.0_arm64.deb").unlink()
    (catch / "1.0.0/tililix-1.0.0-1.aarch64.rpm").unlink()
    r = build(tmp_path, keys, fake_assets(tmp_path, "1.1.0"), "1.1.0", "file:///nonexistent", allow_empty=True,
              out=live, catchup=catch)
    assert r.returncode == 0, r.stderr
    listed = run_cli("missing", "--base", f"file://{live}", "--key", str(keys["dir"] / "pub.asc"),
                     "--versions", "1.0.0", "1.1.0")
    assert listed.stdout.split() == ["1.0.0"], listed.stderr
    catch2 = tmp_path / "c2"
    shutil.copytree(full, catch2 / "1.0.0")
    out = tmp_path / "out"
    r = build(tmp_path, keys, fake_assets(tmp_path, "1.2.0"), "1.2.0", f"file://{live}", out=out,
              catchup=catch2)
    assert r.returncode == 0, r.stderr
    packages = (out / "deb/dists/stable/main/binary-arm64/Packages").read_text()
    assert "tililix_1.0.0_arm64.deb" in packages
    assert (out / "rpm/aarch64/tililix-1.0.0-1.aarch64.rpm").is_file()
    amd64 = (out / "deb/dists/stable/main/binary-amd64/Packages").read_text()
    assert amd64.count("Filename: pool/main/t/tililix/tililix_1.0.0_amd64.deb") == 1
    assert (out / "rpm/x86_64/tililix-1.0.0-1.x86_64.rpm").read_bytes() == \
        (live / "rpm/x86_64/tililix-1.0.0-1.x86_64.rpm").read_bytes()
