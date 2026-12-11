"""Build the signed apt and dnf trees served at the root of tililix.cono.bi.

Run as ``python3 -I tililix_repo.py CMD``. ``fetch`` trusts the live tree only after its signatures verify
against the committed public key; ``missing`` says which releases have a package the live tree lacks; ``add`` places
one release's packages; ``index`` rewrites and signs every
index with the key named by TILILIX_GPG_FPR and TILILIX_GPG_PASSFILE; ``check`` re-verifies the result the
way a client would. Any failure raises RepoError: the deploy must stop.
"""

from __future__ import annotations

import argparse
import atexit
import gzip
import hashlib
import lzma
import os
import re
import shutil
import subprocess
import sys
import tempfile
import urllib.error
import urllib.parse
import urllib.request
import defusedxml.ElementTree as ET
from pathlib import Path

SUITE = "stable"
DEB_ARCHES = ("amd64", "arm64")
RPM_ARCHES = ("x86_64", "aarch64")
POOL = "pool/main/t/tililix"
LIMIT = 25 * 1024 * 1024 - 1  # Cloudflare's per-file asset limit is 25 MiB
# Cloudflare answers 403 (error 1010) to Python's default "Python-urllib/X.Y" User-Agent, so the builder
# names itself; the site is otherwise fetched like any client would.
USER_AGENT = "tililix-repo-builder (+https://github.com/Conobi/tililix)"
MAX_FILES = 20000  # Cloudflare's per-version file limit on the free plan
_VER = r"[0-9]+\.[0-9]+\.[0-9]+"
DEB_RE = re.compile(rf"{POOL}/tililix_({_VER})_(amd64|arm64)\.deb")
RPM_RE = re.compile(rf"tililix-({_VER})-1\.(x86_64|aarch64)\.rpm")
INDEX_RE = re.compile(r"main/binary-(?:amd64|arm64)/Packages(?:\.gz|\.xz)?")
PRIMARY_RE = re.compile(r"repodata/[0-9a-f]{64}-primary\.xml\.gz")
HASH_RE = re.compile(r"[0-9a-f]{64}")
RELEASE_OPTS = [
    "-o", "APT::FTPArchive::Release::Origin=Tililix",
    "-o", "APT::FTPArchive::Release::Label=Tililix",
    "-o", f"APT::FTPArchive::Release::Suite={SUITE}",
    "-o", f"APT::FTPArchive::Release::Codename={SUITE}",
    "-o", f"APT::FTPArchive::Release::Architectures={' '.join(DEB_ARCHES)}",
    "-o", "APT::FTPArchive::Release::Components=main",
    "-o", "APT::FTPArchive::Release::Acquire-By-Hash=yes",
]


class RepoError(Exception):
    """A verification or layout failure; whatever was being built must not be deployed."""


def sha256_file(path: Path) -> str:
    """Hex SHA-256 of a file."""
    return hashlib.sha256(path.read_bytes()).hexdigest()


def http_get(url: str) -> bytes | None:
    """Body of ``url``, or None when it is absent (404 / missing file).

    Only https is accepted, plus ``file:`` and loopback http for tests. A body over the Cloudflare
    asset limit is refused rather than buffered.
    """
    parts = urllib.parse.urlsplit(url)
    local = parts.scheme == "file" or (parts.scheme == "http" and parts.hostname in ("127.0.0.1", "localhost"))
    if parts.scheme != "https" and not local:
        raise RepoError(f"refusing to fetch {url}: https only")
    try:
        request = urllib.request.Request(url, headers={"User-Agent": USER_AGENT})
        with urllib.request.urlopen(request, timeout=60) as response:
            body = response.read(LIMIT + 1)
    except urllib.error.HTTPError as err:
        if err.code == 404:
            return None
        raise RepoError(f"{url}: HTTP {err.code}") from err
    except urllib.error.URLError as err:
        if isinstance(err.reason, FileNotFoundError):
            return None
        raise RepoError(f"{url}: {err.reason}") from err
    if len(body) > LIMIT:
        raise RepoError(f"{url} is larger than {LIMIT} bytes")
    return body


def download_verified(url: str, sha256: str, size: int | None = None) -> bytes:
    """Body of ``url``, which must exist and match the checksum (and size) a signed index promised."""
    body = http_get(url)
    if body is None:
        raise RepoError(f"{url} is listed by a signed index but absent")
    if hashlib.sha256(body).hexdigest() != sha256 or (size is not None and len(body) != size):
        raise RepoError(f"{url} does not match its signed checksum")
    return body


def parse_release(text: str) -> dict[str, tuple[str, int]]:
    """The SHA256 section of a Release file as ``{path: (hash, size)}``."""
    found: dict[str, tuple[str, int]] = {}
    inside = False
    for line in text.splitlines():
        if line.startswith(" "):
            if inside:
                parts = line.split()
                if len(parts) != 3 or not HASH_RE.fullmatch(parts[0]) or not parts[1].isdigit():
                    raise RepoError(f"malformed Release line: {line!r}")
                found[parts[2]] = (parts[0], int(parts[1]))
        else:
            inside = line.strip() == "SHA256:"
    return found


def parse_packages(text: str) -> list[tuple[str, str, int]]:
    """``(Filename, SHA256, Size)`` of every stanza; any name outside our pool layout is refused."""
    found = []
    for block in text.split("\n\n"):
        fields = dict(
            line.split(": ", 1) for line in block.splitlines() if ": " in line and not line.startswith(" ")
        )
        if not fields:
            continue
        name, sha, size = fields.get("Filename", ""), fields.get("SHA256", ""), fields.get("Size", "")
        if not DEB_RE.fullmatch(name) or not HASH_RE.fullmatch(sha) or not size.isdigit():
            raise RepoError(f"unexpected package entry {name!r} in a Packages index")
        found.append((name, sha, int(size)))
    return found


class Keyring:
    """A private GNUPGHOME holding only the committed public key; every check is against that key alone."""

    def __init__(self, asc: Path):
        self.home = tempfile.mkdtemp(prefix="tililix-ring-")
        atexit.register(self.close)
        self._gpg("--import", str(asc))
        listing = self._gpg("--with-colons", "--show-keys", str(asc)).stdout.decode()
        self.primaries: set[str] = set()
        previous = ""
        for line in listing.splitlines():
            fields = line.split(":")
            if fields[0] == "fpr" and previous == "pub":
                self.primaries.add(fields[9])
            if fields[0] in ("pub", "sub"):
                previous = fields[0]
        if not self.primaries:
            raise RepoError(f"{asc} holds no public key")

    def close(self) -> None:
        """Stop the agent gpg may have started and delete the home."""
        subprocess.run(["gpgconf", "--homedir", self.home, "--kill", "gpg-agent"], capture_output=True)
        shutil.rmtree(self.home, ignore_errors=True)

    def _gpg(self, *args: str, check: bool = True) -> subprocess.CompletedProcess:
        proc = subprocess.run(["gpg", "--homedir", self.home, "--batch", "--no-tty", *args], capture_output=True)
        if check and proc.returncode != 0:
            raise RepoError(f"gpg {args[0]} failed: {proc.stderr.decode().strip()}")
        return proc

    def _judge(self, status: str, code: int) -> None:
        bad = any(token in status for token in ("BADSIG", "EXPKEYSIG", "REVKEYSIG", "ERRSIG"))
        if code != 0 or bad or "GOODSIG" not in status:
            raise RepoError("signature check failed: not a good signature from the committed key")
        signers = {l.split()[11] for l in status.splitlines() if l.startswith("[GNUPG:] VALIDSIG")}
        if not signers or not signers <= self.primaries:
            raise RepoError("signature check failed: signed by a key the committed key file does not hold")

    def verify_clearsigned(self, signed: bytes) -> str:
        """The text of a clearsigned document (an InRelease), once its signature verifies."""
        with tempfile.TemporaryDirectory() as tmp:
            src, status = Path(tmp) / "in", Path(tmp) / "status"
            src.write_bytes(signed)
            proc = self._gpg("--status-file", str(status), "--decrypt", str(src), check=False)
            self._judge(status.read_text() if status.exists() else "", proc.returncode)
            return proc.stdout.decode()

    def verify_detached(self, data: bytes, signature: bytes) -> None:
        """Raise unless ``signature`` is a good detached signature of ``data``."""
        with tempfile.TemporaryDirectory() as tmp:
            src, sig, status = Path(tmp) / "data", Path(tmp) / "sig", Path(tmp) / "status"
            src.write_bytes(data)
            sig.write_bytes(signature)
            proc = self._gpg("--status-file", str(status), "--verify", str(sig), str(src), check=False)
            self._judge(status.read_text() if status.exists() else "", proc.returncode)


def _declared(cmd: list[str]) -> list[str]:
    return subprocess.run(cmd, capture_output=True, text=True, check=True).stdout.split()


def add_assets(tree: Path, assets: Path, version: str, partial: bool = False) -> list[Path]:
    """Place this release's four packages in the tree and return the rpms that are new (to be signed).

    ``partial`` is for older releases caught up after a cancelled publish: some had no arm64 build, so
    absent packages are skipped, as long as the release brings at least one.

    Each package must declare the name, version and architecture its file name claims. A deb already
    in the pool must be byte-identical; an rpm already in the tree is kept untouched, because rpm
    signatures are not byte-stable and the published one is the one clients have cached.
    """
    if not re.fullmatch(_VER, version):
        raise RepoError(f"{version!r} is not X.Y.Z")
    new_rpms: list[Path] = []
    placed = 0
    for deb_arch, rpm_arch in zip(DEB_ARCHES, RPM_ARCHES):
        deb = assets / f"tililix_{version}_{deb_arch}.deb"
        rpm = assets / f"tililix-{version}-1.{rpm_arch}.rpm"
        if not partial:
            for path in (deb, rpm):
                if not path.is_file():
                    raise RepoError(f"release asset {path.name} is missing")
        placed += _add_pair(tree, version, deb, deb_arch, rpm, rpm_arch, new_rpms)
    if not placed:
        raise RepoError(f"release {version} has no package")
    return new_rpms


def _add_pair(tree: Path, version: str, deb: Path, deb_arch: str, rpm: Path, rpm_arch: str,
              new_rpms: list[Path]) -> int:
    """Place one architecture's deb and rpm (each if it exists); return how many files were present."""
    placed = 0
    if deb.is_file():
        placed += 1
        want = ["Package:", "tililix", "Version:", version, "Architecture:", deb_arch]
        got = _declared(["dpkg-deb", "-f", str(deb), "Package", "Version", "Architecture"])
        if got != want:
            raise RepoError(f"{deb.name} declares {got}, expected {want}")
        deb_dest = tree / "deb" / POOL / deb.name
        if deb_dest.exists():
            if sha256_file(deb_dest) != sha256_file(deb):
                raise RepoError(f"{deb.name} is already published with different content")
        else:
            deb_dest.parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(deb, deb_dest)
    if rpm.is_file():
        placed += 1
        want = ["tililix", f"{version}-1", rpm_arch]
        got = _declared(["rpm", "-qp", "--qf", "%{NAME} %{VERSION}-%{RELEASE} %{ARCH}\n", str(rpm)])
        if got != want:
            raise RepoError(f"{rpm.name} declares {got}, expected {want}")
        rpm_dest = tree / "rpm" / rpm_arch / rpm.name
        if not rpm_dest.exists():
            rpm_dest.parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(rpm, rpm_dest)
            new_rpms.append(rpm_dest)
    return placed


def signing_subkey(primary: str) -> str:
    """Fingerprint of the one valid signing subkey in the current GNUPGHOME, which must belong to ``primary``."""
    listing = subprocess.run(["gpg", "--batch", "--list-secret-keys", "--with-colons"], capture_output=True,
                             text=True, check=True).stdout
    found_primary, subkeys, current = "", [], None
    for line in listing.splitlines():
        fields = line.split(":")
        if fields[0] in ("sec", "ssb"):
            usable = fields[1] not in ("r", "e", "i", "d")
            current = (fields[0], usable and "s" in fields[11])
        elif fields[0] == "fpr" and current:
            if current[0] == "sec":
                found_primary = fields[9]
            elif current[1]:
                subkeys.append(fields[9])
            current = None
    if found_primary != primary:
        raise RepoError(f"the imported secret key is {found_primary or 'absent'}, expected {primary}")
    if len(subkeys) != 1:
        raise RepoError(f"expected exactly one valid signing subkey, found {len(subkeys)}")
    return subkeys[0]


def _store(path: Path, body: bytes) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes(body)


def _apt_indexes(base: str, ring: Keyring, state: Path | None) -> list[tuple[str, bytes]]:
    """``(path, body)`` of every Packages index the verified live InRelease lists, each checked against its
    hash; with ``state`` they are kept there so the next generation can still serve them by hash to a client
    that started an update mid-deploy."""
    inrelease = http_get(f"{base}/deb/dists/{SUITE}/InRelease")
    if inrelease is None:
        raise RepoError("the live InRelease is absent")
    indexes = []
    for path, (sha, size) in sorted(parse_release(ring.verify_clearsigned(inrelease)).items()):
        if INDEX_RE.fullmatch(path):
            body = download_verified(f"{base}/deb/dists/{SUITE}/{path}", sha, size)
            if state is not None:
                _store(state / "old-by-hash" / Path(path).parent / sha, body)
            indexes.append((path, body))
    return indexes


def fetch_apt(base: str, ring: Keyring, tree: Path, state: Path) -> None:
    """Copy every deb the signed live InRelease promises into ``tree``."""
    for path, body in _apt_indexes(base, ring, state):
        if path.endswith("/Packages"):
            for name, sha, size in parse_packages(body.decode()):
                _store(tree / "deb" / name, download_verified(f"{base}/deb/{name}", sha, size))


def _rpm_listing(base: str, ring: Keyring, arch: str) -> list[tuple[str, str]]:
    """``(href, sha256)`` of every rpm the verified live repomd of ``arch`` promises."""
    root = f"{base}/rpm/{arch}"
    repomd = http_get(f"{root}/repodata/repomd.xml")
    if repomd is None:
        raise RepoError(f"{arch}: the live repomd.xml is absent")
    signature = http_get(f"{root}/repodata/repomd.xml.asc")
    if signature is None:
        raise RepoError(f"{arch}: repomd.xml.asc is absent")
    ring.verify_detached(repomd, signature)
    primary = None
    for data in ET.fromstring(repomd).findall("{*}data"):
        if data.get("type") == "primary":
            primary = (data.find("{*}location").get("href"), data.find("{*}checksum").text)
    if primary is None or not PRIMARY_RE.fullmatch(primary[0]):
        raise RepoError(f"{arch}: repomd.xml has no gzip primary index")
    listing = gzip.decompress(download_verified(f"{root}/{primary[0]}", primary[1]))
    found = []
    for package in ET.fromstring(listing).findall("{*}package"):
        href = package.find("{*}location").get("href")
        match = RPM_RE.fullmatch(href)
        if not match or match.group(2) != arch:
            raise RepoError(f"{arch}: unexpected rpm entry {href!r}")
        found.append((href, package.find("{*}checksum").text))
    return found


def fetch_rpm(base: str, ring: Keyring, tree: Path) -> None:
    """Copy every rpm the signed live repomd of each architecture promises into ``tree``."""
    for arch in RPM_ARCHES:
        for href, sha in _rpm_listing(base, ring, arch):
            _store(tree / "rpm" / arch / href, download_verified(f"{base}/rpm/{arch}/{href}", sha))


def _live_is_empty(base: str, allow_empty: bool) -> bool:
    """True for a deliberate empty start. That needs ``allow_empty`` and a clean 404 for the apt InRelease and
    every repomd.xml: any other answer is an error (``http_get`` raises), and a site with only some of them is
    broken, not new."""
    probes = [f"{base}/deb/dists/{SUITE}/InRelease"] + [f"{base}/rpm/{a}/repodata/repomd.xml" for a in RPM_ARCHES]
    absent = [http_get(url) is None for url in probes]
    if not any(absent):
        return False
    if not all(absent):
        raise RepoError("the live site has only part of its indexes: refusing to start from nothing")
    if not allow_empty:
        raise RepoError("the live InRelease is absent: set TILILIX_ALLOW_EMPTY=1 only for the very first publish")
    print("tililix_repo: WARNING: the live site is empty; starting from nothing "
          "(TILILIX_ALLOW_EMPTY is set: unset it once the first release is live)", file=sys.stderr)
    return True


def fetch_all(base: str, ring: Keyring, tree: Path, state: Path, allow_empty: bool) -> None:
    """Verify the tree served at ``base`` and copy its packages into ``tree``."""
    base = base.rstrip("/")
    if _live_is_empty(base, allow_empty):
        return
    fetch_apt(base, ring, tree, state)
    fetch_rpm(base, ring, tree)


def live_packages(base: str, ring: Keyring, allow_empty: bool) -> set[str]:
    """File names of the packages the verified live indexes list (only the indexes are downloaded)."""
    base = base.rstrip("/")
    if _live_is_empty(base, allow_empty):
        return set()
    found = set()
    for path, body in _apt_indexes(base, ring, None):
        if path.endswith("/Packages"):
            found.update(Path(name).name for name, _sha, _size in parse_packages(body.decode()))
    for arch in RPM_ARCHES:
        found.update(Path(href).name for href, _sha in _rpm_listing(base, ring, arch))
    return found


def package_names(version: str) -> list[str]:
    """The four package file names a complete release has."""
    return [f"tililix_{version}_{a}.deb" for a in DEB_ARCHES] + [f"tililix-{version}-1.{a}.rpm" for a in RPM_ARCHES]


def _sign(args: list[str], src: Path, out: Path) -> None:
    fpr, passfile = os.environ["TILILIX_GPG_FPR"], os.environ["TILILIX_GPG_PASSFILE"]
    subprocess.run(["gpg", "--batch", "--yes", "--pinentry-mode", "loopback", "--passphrase-file", passfile,
                    "--digest-algo", "SHA512", "-u", f"{fpr}!", *args, "-o", str(out), str(src)],
                   check=True, capture_output=True)


def index_apt(tree: Path, state: Path) -> None:
    """Regenerate Packages*, Release, InRelease, Release.gpg and the by-hash copies for the whole pool."""
    deb = tree / "deb"
    suite = deb / "dists" / SUITE
    shutil.rmtree(suite, ignore_errors=True)
    for arch in DEB_ARCHES:
        directory = suite / "main" / f"binary-{arch}"
        directory.mkdir(parents=True)
        packages = subprocess.run(["apt-ftparchive", "--arch", arch, "packages", "pool/main"], cwd=deb,
                                  capture_output=True, check=True).stdout
        (directory / "Packages").write_bytes(packages)
        (directory / "Packages.gz").write_bytes(gzip.compress(packages, 9, mtime=0))
        (directory / "Packages.xz").write_bytes(lzma.compress(packages, preset=9 | lzma.PRESET_EXTREME))
    release = subprocess.run(["apt-ftparchive", *RELEASE_OPTS, "release", f"dists/{SUITE}"], cwd=deb,
                             capture_output=True, check=True).stdout
    (suite / "Release").write_bytes(release)
    _sign(["--clearsign"], suite / "Release", suite / "InRelease")
    _sign(["--armor", "--detach-sign"], suite / "Release", suite / "Release.gpg")
    for path, (sha, _size) in parse_release(release.decode()).items():
        if INDEX_RE.fullmatch(path):
            target = suite / Path(path).parent / "by-hash" / "SHA256" / sha
            target.parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(suite / path, target)
    for old in (state / "old-by-hash").rglob("*") if (state / "old-by-hash").exists() else []:
        if old.is_file():
            target = suite / old.relative_to(state / "old-by-hash").parent / "by-hash" / "SHA256" / old.name
            if not target.exists():
                target.parent.mkdir(parents=True, exist_ok=True)
                shutil.copyfile(old, target)


def index_rpm(tree: Path) -> None:
    """Regenerate each architecture's repodata (gzip, so any client and this module can read it) and sign repomd.xml."""
    for arch in RPM_ARCHES:
        directory = tree / "rpm" / arch
        shutil.rmtree(directory / "repodata", ignore_errors=True)
        subprocess.run(["createrepo_c", "--general-compress-type=gz", str(directory)], check=True, capture_output=True)
        repomd = directory / "repodata" / "repomd.xml"
        _sign(["--armor", "--detach-sign"], repomd, repomd.with_name("repomd.xml.asc"))


def check_tree(tree: Path, key: Path, expect_version: str) -> None:
    """Verify the finished tree like a client: signatures, hashes, nothing unlisted, the new version present
    for every architecture, and Cloudflare's per-file and per-version limits."""
    ring = Keyring(key)
    tree = tree.resolve()
    served = tree / "gpg.key"
    if not served.is_file() or served.read_bytes() != key.read_bytes():
        raise RepoError("the served gpg.key is not the committed public key")
    release = tree / "deb" / "dists" / SUITE
    ring.verify_detached((release / "Release").read_bytes(), (release / "Release.gpg").read_bytes())
    with tempfile.TemporaryDirectory() as tmp:
        copy = Path(tmp) / "tree"
        fetch_all(f"file://{tree}", ring, copy, Path(tmp) / "state", allow_empty=False)
        def packages(root: Path) -> set[str]:
            return {str(p.relative_to(root)) for p in root.rglob("*") if p.suffix in (".deb", ".rpm")}
        if packages(tree) != packages(copy):
            raise RepoError("the tree holds packages its signed indexes do not list, or the reverse")
        for deb_arch, rpm_arch in zip(DEB_ARCHES, RPM_ARCHES):
            if f"deb/{POOL}/tililix_{expect_version}_{deb_arch}.deb" not in packages(copy):
                raise RepoError(f"{expect_version} is missing for {deb_arch}")
            if f"rpm/{rpm_arch}/tililix-{expect_version}-1.{rpm_arch}.rpm" not in packages(copy):
                raise RepoError(f"{expect_version} is missing for {rpm_arch}")
    files = [p for p in tree.rglob("*") if p.is_file()]
    if len(files) >= MAX_FILES:
        raise RepoError(f"{len(files)} files: over Cloudflare's per-version limit")
    big = [p.name for p in files if p.stat().st_size > LIMIT]
    if big:
        raise RepoError(f"over Cloudflare's 25 MiB per-file limit: {big}")


def main(argv: list[str] | None = None) -> int:
    """Command-line entry point; returns the exit status."""
    parser = argparse.ArgumentParser(description=__doc__)
    sub = parser.add_subparsers(dest="cmd", required=True)
    p = sub.add_parser("fetch")
    p.add_argument("--base", required=True)
    p.add_argument("--key", type=Path, required=True)
    p.add_argument("--tree", type=Path, required=True)
    p.add_argument("--state", type=Path, required=True)
    p.add_argument("--allow-empty", action="store_true")
    p = sub.add_parser("missing")
    p.add_argument("--base", required=True)
    p.add_argument("--key", type=Path, required=True)
    p.add_argument("--allow-empty", action="store_true")
    p.add_argument("--versions", nargs="+", required=True)
    p = sub.add_parser("add")
    p.add_argument("--tree", type=Path, required=True)
    p.add_argument("--assets", type=Path, required=True)
    p.add_argument("--version", required=True)
    p.add_argument("--new-rpms", type=Path, required=True)
    p.add_argument("--partial", action="store_true")
    p = sub.add_parser("index")
    p.add_argument("--tree", type=Path, required=True)
    p.add_argument("--state", type=Path, required=True)
    p = sub.add_parser("check")
    p.add_argument("--tree", type=Path, required=True)
    p.add_argument("--key", type=Path, required=True)
    p.add_argument("--expect-version", required=True)
    p = sub.add_parser("signing-subkey")
    p.add_argument("--primary", required=True)
    args = parser.parse_args(argv)
    try:
        if args.cmd == "fetch":
            fetch_all(args.base, Keyring(args.key), args.tree, args.state, args.allow_empty)
        elif args.cmd == "missing":
            for version in args.versions:
                if not re.fullmatch(_VER, version):
                    raise RepoError(f"{version!r} is not X.Y.Z")
            live = live_packages(args.base, Keyring(args.key), args.allow_empty)
            print("\n".join(v for v in args.versions if not set(package_names(v)) <= live))
        elif args.cmd == "add":
            new = add_assets(args.tree, args.assets, args.version, args.partial)
            args.new_rpms.write_text("".join(f"{p}\n" for p in new))
        elif args.cmd == "index":
            index_apt(args.tree, args.state)
            index_rpm(args.tree)
        elif args.cmd == "check":
            check_tree(args.tree, args.key, args.expect_version)
        else:
            print(signing_subkey(args.primary))
    except (RepoError, subprocess.CalledProcessError) as err:
        detail = err.stderr.decode().strip() if isinstance(err, subprocess.CalledProcessError) and err.stderr else err
        print(f"tililix_repo: error: {detail}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
