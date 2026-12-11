"""Static checks of the Worker config, the cache rules and the client files."""

import json
import re
from pathlib import Path

REPO = Path(__file__).resolve().parents[1]
IMMUTABLE = "public, max-age=31536000, immutable"


def cache_control(path: str) -> str | None:
    """Evaluate _headers for one path the way Cloudflare documents it: file order, comma-joined repeats, `!` detaches."""
    headers: dict[str, str] = {}
    pattern = None
    for raw in (REPO / "_headers").read_text().splitlines():
        if not raw.strip() or raw.startswith("#"):
            continue
        if not raw.startswith(" "):
            regex = re.escape(raw.strip()).replace(r"\*", ".*")
            regex = re.sub(r":[A-Za-z]\w*", "[^/]+", regex.replace("\\:", ":"))
            pattern = re.compile(regex)
            continue
        if pattern and pattern.fullmatch(path):
            line = raw.strip()
            if line.startswith("! "):
                headers.pop(line[2:].strip(), None)
            else:
                name, value = line.split(":", 1)
                headers[name] = f"{headers[name]}, {value.strip()}" if name in headers else value.strip()
    return headers.get("Cache-Control")


def test_indexes_are_never_cached_and_packages_are_immutable():
    h = "a" * 64
    for path in ["/gpg.key", "/tililix.repo", "/tililix.sources",
                 "/deb/dists/stable/InRelease", "/deb/dists/stable/Release",
                 "/deb/dists/stable/Release.gpg",
                 "/deb/dists/stable/main/binary-amd64/Packages.xz",
                 "/rpm/x86_64/repodata/repomd.xml", "/rpm/aarch64/repodata/repomd.xml.asc",
                 f"/rpm/x86_64/repodata/{h}-primary.xml.gz"]:
        assert cache_control(path) == "no-cache", path
    for path in [f"/deb/dists/stable/main/binary-arm64/by-hash/SHA256/{h}",
                 "/deb/pool/main/t/tililix/tililix_1.1.0_amd64.deb",
                 "/rpm/x86_64/tililix-1.1.0-1.x86_64.rpm"]:
        assert cache_control(path) == IMMUTABLE, path


def test_headers_stay_within_cloudflare_limits():
    lines = (REPO / "_headers").read_text().splitlines()
    rules = [l for l in lines if l and not l.startswith((" ", "#"))]
    assert len(rules) <= 100
    assert all(len(l) <= 2000 for l in lines)
    assert all(r.count("*") <= 1 for r in rules)


def test_only_the_root_redirects_to_the_install_instructions():
    rules = [l.split() for l in (REPO / "_redirects").read_text().splitlines() if l.strip() and not l.startswith("#")]
    # One exact rule: a wildcard or a placeholder could shadow a repository file.
    assert rules == [["/", "https://github.com/Conobi/tililix#install", "302"]]

def test_worker_config_serves_a_route_not_a_host():
    config = json.loads((REPO / "wrangler.jsonc").read_text())
    assert config["name"] == "tililix"
    assert config["routes"] == [{"pattern": "tililix.cono.bi/*", "zone_name": "cono.bi"}]
    assert config["assets"] == {"directory": "./public", "html_handling": "none", "not_found_handling": "none"}
    assert "main" not in config
    assert not any("custom_domain" in route for route in config["routes"])  # a route on a proxied record only
    assert config["workers_dev"] is False and config["preview_urls"] is False


def test_staging_config_has_no_route():
    config = json.loads((REPO / "wrangler.staging.jsonc").read_text())
    assert config["name"] == "tililix-staging" and config["workers_dev"] is True
    assert "routes" not in config and config["assets"]["directory"] == "./public"
    assert config["assets"]["not_found_handling"] == "none"  # a fallback page would hide the clean 404s


def test_client_files_demand_signatures():
    sources = (REPO / "tililix.sources").read_text()
    assert "Signed-By: /etc/apt/keyrings/tililix.asc\n" in sources
    assert "Suites: stable\n" in sources and "Components: main\n" in sources
    repo = (REPO / "tililix.repo").read_text()
    assert "gpgcheck=1\n" in repo and "repo_gpgcheck=1\n" in repo
    assert "baseurl=https://tililix.cono.bi/rpm/$basearch\n" in repo
    assert "gpgkey=https://tililix.cono.bi/gpg.key\n" in repo
