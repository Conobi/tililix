/** Pure rules that turn an asset name, a repository path or a user agent into a counted download. */

/** Package format of a download. */
export type Format = "deb" | "rpm" | "tarball" | "flatpak";
/** Architecture, normalised: `.deb` `amd64` is `x86_64` and `arm64` is `aarch64`. */
export type Arch = "x86_64" | "aarch64";

/** What a counted download is: always built from regex captures, never from raw input. */
export interface Identity {
  version: string;
  format: Format;
  arch: Arch;
}

/** The only user agents that count as an install: apt's own methods, libdnf/dnf5/microdnf, and zypper. */
export const PACKAGE_MANAGER_AGENTS = /^Debian APT-HTTP\/|^ZYpp|[dD][nN][fF]/;

/** Our own tooling (`tililix-repo-builder`, `tililix-check`) is never a download. */
export const OWN_TRAFFIC_MARKER = "tililix-";

// No leading zeros and at most nine digits per part: a real release, and a number that sorts safely.
const VER = String.raw`((?:0|[1-9]\d{0,8})\.(?:0|[1-9]\d{0,8})\.(?:0|[1-9]\d{0,8}))`;
const MAX_NAME = 512;

const ARCH: Readonly<Record<string, Arch>> = {
  amd64: "x86_64",
  x86_64: "x86_64",
  arm64: "aarch64",
  aarch64: "aarch64",
};

const ASSETS: readonly (readonly [Format, RegExp])[] = [
  ["deb", new RegExp(`^tililix_${VER}_(amd64|arm64)\\.deb$`)],
  ["rpm", new RegExp(`^tililix-${VER}-1\\.(x86_64|aarch64)\\.rpm$`)],
  ["tarball", new RegExp(`^tililix-${VER}-(x86_64|aarch64)-linux\\.tar\\.zst$`)],
  ["flatpak", new RegExp(`^tililix-${VER}-(x86_64|aarch64)\\.flatpak$`)],
];
const REPO_DEB = new RegExp(`^/deb/pool/main/t/tililix/tililix_${VER}_(amd64|arm64)\\.deb$`);
const REPO_RPM = new RegExp(`^/rpm/(x86_64|aarch64)/tililix-${VER}-1\\.(x86_64|aarch64)\\.rpm$`);

/** Identity of a GitHub release asset, or null for anything that is not a Tililix package. */
export function parseAsset(name: string): Identity | null {
  if (name.length > MAX_NAME) return null;
  for (const [format, pattern] of ASSETS) {
    const m = pattern.exec(name);
    if (m !== null) return { version: m[1]!, format, arch: ARCH[m[2]!]! };
  }
  return null;
}

/** Identity of a package file path on the repository host; an rpm's directory and file arch must agree. */
export function parseRepoPath(path: string): Identity | null {
  if (path.length > MAX_NAME) return null;
  const deb = REPO_DEB.exec(path);
  if (deb !== null) return { version: deb[1]!, format: "deb", arch: ARCH[deb[2]!]! };
  const rpm = REPO_RPM.exec(path);
  if (rpm !== null && rpm[1] === rpm[3]) return { version: rpm[2]!, format: "rpm", arch: ARCH[rpm[1]!]! };
  return null;
}

/** The three analytics dimensions that decide whether a row is a download. */
export interface RepoObservation {
  path: string;
  userAgent: string;
  status: number;
}

/** Identity if the row is a package manager fetching a package with a 200; null otherwise (206 resumes are an accepted undercount). */
export function repoDownload(row: RepoObservation): Identity | null {
  if (row.status !== 200) return null;
  if (row.userAgent.includes(OWN_TRAFFIC_MARKER)) return null;
  if (!PACKAGE_MANAGER_AGENTS.test(row.userAgent)) return null;
  return parseRepoPath(row.path);
}

/** Numeric three-part comparison for versions that passed `parseAsset`/`parseRepoPath`; negative if `a` is older. */
export function compareVersions(a: string, b: string): number {
  const pa = a.split(".").map(Number);
  const pb = b.split(".").map(Number);
  for (let i = 0; i < 3; i++) {
    const diff = (pa[i] ?? 0) - (pb[i] ?? 0);
    if (diff !== 0) return diff;
  }
  return 0;
}
