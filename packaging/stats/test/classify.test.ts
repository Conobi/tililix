import { describe, expect, it } from "vitest";
import { compareVersions, parseAsset, parseRepoPath, repoDownload } from "../src/classify";

describe("parseAsset", () => {
  it.each([
    ["tililix_1.2.3_amd64.deb", { version: "1.2.3", format: "deb", arch: "x86_64" }],
    ["tililix_1.2.3_arm64.deb", { version: "1.2.3", format: "deb", arch: "aarch64" }],
    ["tililix-1.2.3-1.x86_64.rpm", { version: "1.2.3", format: "rpm", arch: "x86_64" }],
    ["tililix-1.2.3-1.aarch64.rpm", { version: "1.2.3", format: "rpm", arch: "aarch64" }],
    ["tililix-10.20.30-x86_64-linux.tar.zst", { version: "10.20.30", format: "tarball", arch: "x86_64" }],
    ["tililix-1.2.3-aarch64.flatpak", { version: "1.2.3", format: "flatpak", arch: "aarch64" }],
  ])("accepts %s", (name, identity) => {
    expect(parseAsset(name)).toEqual(identity);
  });

  it.each([
    "PKGBUILD",
    ".SRCINFO",
    "SHA256SUMS",
    "tililix-1.2.3.tar.gz",
    "tililix_1.2.3_i386.deb",
    "tililix_1.2.3.4_amd64.deb",
    "tililix_01.2.3_amd64.deb",
    "tililix_1.2_amd64.deb",
    "tililix_1.2.3_amd64.deb.sig",
    "xtililix_1.2.3_amd64.deb",
    "tililix_1.2.3_amd64.deb\n",
    "tililix-1.2.3-1.armv7.rpm",
    "tililix-1.2.3-2.x86_64.rpm",
    "tililix-1.2.3-x86_64.flatpak.sha256",
    "../tililix_1.2.3_amd64.deb",
    "tililix_1234567890.2.3_amd64.deb",
    `tililix_1.2.3_amd64.deb${"a".repeat(10_000)}`,
    "",
  ])("refuses %j", (name) => {
    expect(parseAsset(name)).toBeNull();
  });
});

describe("parseRepoPath", () => {
  it("accepts the pool layout", () => {
    expect(parseRepoPath("/deb/pool/main/t/tililix/tililix_1.1.0_amd64.deb")).toEqual({ version: "1.1.0", format: "deb", arch: "x86_64" });
    expect(parseRepoPath("/deb/pool/main/t/tililix/tililix_1.1.0_arm64.deb")).toEqual({ version: "1.1.0", format: "deb", arch: "aarch64" });
    expect(parseRepoPath("/rpm/x86_64/tililix-1.1.0-1.x86_64.rpm")).toEqual({ version: "1.1.0", format: "rpm", arch: "x86_64" });
    expect(parseRepoPath("/rpm/aarch64/tililix-1.1.0-1.aarch64.rpm")).toEqual({ version: "1.1.0", format: "rpm", arch: "aarch64" });
  });

  it.each([
    "/rpm/x86_64/tililix-1.1.0-1.aarch64.rpm",
    "/rpm/aarch64/tililix-1.1.0-1.x86_64.rpm",
    "/rpm/noarch/tililix-1.1.0-1.x86_64.rpm",
    "/deb/pool/main/t/tililix/tililix_1.1.0.1_amd64.deb",
    "/deb/pool/main/t/tililix/tililix_01.2.3_amd64.deb",
    "/deb/pool/main/t/tililix/../tililix_1.1.0_amd64.deb",
    "/deb/pool/main/t/tililix/../../../../etc/passwd",
    "/deb/pool/main/t/tililix/tililix_1.1.0_amd64.deb/",
    "/deb/pool/main/t/tililix/tililix_<script>_amd64.deb",
    "/deb/pool/main/t/tililix/tililix_1.1.0_i386.deb",
    "/deb/dists/stable/InRelease",
    "/deb/pool/main/t/other/tililix_1.1.0_amd64.deb",
    "/gpg.key",
    "/stats",
    `/deb/pool/main/t/tililix/tililix_1.1.0_amd64.deb${"a".repeat(10_000)}`,
    "",
  ])("refuses %j", (path) => {
    expect(parseRepoPath(path)).toBeNull();
  });
});

describe("repoDownload", () => {
  const path = "/deb/pool/main/t/tililix/tililix_1.1.0_amd64.deb";
  const identity = { version: "1.1.0", format: "deb", arch: "x86_64" };

  it.each([
    "Debian APT-HTTP/1.3 (3.0.4)",
    "Debian APT-HTTP/1.3 (3.2.2)",
    "libdnf (Fedora Linux 44; container; Linux.x86_64)",
    "dnf5/5.2.1",
    "microdnf",
    "DNF/4.14",
    "ZYpp 17.31.0 (curl 8.0)",
  ])("counts %s", (userAgent) => {
    expect(repoDownload({ path, userAgent, status: 200 })).toEqual(identity);
  });

  it.each([
    "curl/8.5.0",
    "Mozilla/5.0 (X11; Linux x86_64) Firefox/130.0",
    "",
    "tililix-check",
    "tililix-repo-builder (+https://github.com/Conobi/tililix)",
    "Debian APT-HTTP/1.3 (3.0.4) tililix-check",
    "libdnf tililix-check",
    "debian APT-HTTP/1.3",
    "xDebian APT-HTTP/1.3",
    "zypp",
    "Python-urllib/3.12",
  ])("ignores %j", (userAgent) => {
    expect(repoDownload({ path, userAgent, status: 200 })).toBeNull();
  });

  it.each([206, 304, 404, 403, 500, 0])("ignores status %i", (status) => {
    expect(repoDownload({ path, userAgent: "Debian APT-HTTP/1.3 (3.0.4)", status })).toBeNull();
  });

  it("ignores hostile paths and survives a 10 KB user agent", () => {
    expect(repoDownload({ path: "/deb/pool/main/t/tililix/<script>.deb", userAgent: "Debian APT-HTTP/1.3", status: 200 })).toBeNull();
    expect(repoDownload({ path, userAgent: `Debian APT-HTTP/1.3 ${"x".repeat(10_000)}`, status: 200 })).toEqual(identity);
    expect(repoDownload({ path, userAgent: `curl ${"x".repeat(10_000)}`, status: 200 })).toBeNull();
    expect(repoDownload({ path, userAgent: `${"x".repeat(10_000)} tililix-check`, status: 200 })).toBeNull();
  });
});

describe("compareVersions", () => {
  it("orders numerically, not lexically", () => {
    expect(compareVersions("1.10.0", "1.9.0")).toBeGreaterThan(0);
    expect(compareVersions("1.0.0", "1.0.0")).toBe(0);
    expect(compareVersions("0.9.9", "1.0.0")).toBeLessThan(0);
    expect(["1.1.0", "1.0.0", "1.10.0"].sort(compareVersions)).toEqual(["1.0.0", "1.1.0", "1.10.0"]);
  });
});
