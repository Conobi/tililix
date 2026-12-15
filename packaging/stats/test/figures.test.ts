import { describe, expect, it } from "vitest";
import { computeFigures, type RepoRow, type SnapshotRow } from "../src/figures";

const TODAY = "2026-12-20"; // window start W = 2026-11-20
const START = "2026-12-01";
const DEB = "tililix_1.2.0_amd64.deb";
const DEB_PATH = "/deb/pool/main/t/tililix/tililix_1.2.0_amd64.deb";
const APT = "Debian APT-HTTP/1.3 (3.0.4)";

const snap = (day: string, asset: string, downloads: number): SnapshotRow => ({ day, asset, downloads });
const row = (day: string, requests: number, over: Partial<RepoRow> = {}): RepoRow => ({
  day, path: DEB_PATH, userAgent: APT, status: 200, requests, sampleInterval: 1, ...over,
});
const line = (f: ReturnType<typeof computeFigures>, version: string, format: string, arch: string) =>
  f.versions.find((v) => v.version === version)?.lines.find((l) => l.format === format && l.arch === arch);

describe("empty and ignored input", () => {
  it("reports zeros on an empty database", () => {
    expect(computeFigures([], [], START, TODAY)).toEqual({ last30: 0, estimated: false, versions: [] });
  });

  it("ignores assets and paths that are not downloads", () => {
    const f = computeFigures(
      [snap("2026-12-20", "SHA256SUMS", 99), snap("2026-12-20", "tililix-1.2.0.tar.gz", 99)],
      [row("2026-12-10", 5, { path: "/gpg.key" })],
      START, TODAY,
    );
    expect(f.versions).toEqual([]);
  });
});

describe("GitHub counts", () => {
  it("totals the newest snapshot and measures the window from the newest snapshot at or before it", () => {
    const f = computeFigures(
      [snap("2026-11-01", DEB, 10), snap("2026-11-20", DEB, 40), snap("2026-11-25", DEB, 60), snap("2026-12-20", DEB, 100)],
      [], START, TODAY,
    );
    expect(line(f, "1.2.0", "deb", "x86_64")).toEqual({ format: "deb", arch: "x86_64", total: 100, last30: 60 });
    expect(f.last30).toBe(60);
  });

  it("uses the earliest snapshot as base when none is old enough and the history starts there", () => {
    const f = computeFigures([snap("2026-12-14", DEB, 7), snap("2026-12-20", DEB, 10)], [], START, TODAY);
    expect(line(f, "1.2.0", "deb", "x86_64")?.last30).toBe(3);
  });

  it("counts an asset released inside the window from zero", () => {
    const newAsset = "tililix_1.3.0_amd64.deb";
    const f = computeFigures(
      [snap("2026-11-01", DEB, 10), snap("2026-12-18", newAsset, 4), snap("2026-12-20", newAsset, 9), snap("2026-12-20", DEB, 10)],
      [], START, TODAY,
    );
    expect(line(f, "1.3.0", "deb", "x86_64")).toMatchObject({ total: 9, last30: 9 });
    expect(line(f, "1.2.0", "deb", "x86_64")).toMatchObject({ total: 10, last30: 0 });
  });

  it("clamps a count that went down at zero", () => {
    const f = computeFigures([snap("2026-11-10", DEB, 50), snap("2026-12-20", DEB, 3)], [], START, TODAY);
    expect(line(f, "1.2.0", "deb", "x86_64")).toMatchObject({ total: 3, last30: 0 });
  });

  it("keeps the last known count of a deleted asset in the totals", () => {
    const gone = "tililix_1.0.0_amd64.deb";
    const f = computeFigures([snap("2026-11-10", gone, 80), snap("2026-12-05", gone, 90), snap("2026-12-20", DEB, 1)], [], START, TODAY);
    expect(line(f, "1.0.0", "deb", "x86_64")).toMatchObject({ total: 90, last30: 10 });
  });

  it("does not treat a snapshot gap at the window start as a new asset", () => {
    const f = computeFigures([snap("2026-11-01", "tililix_1.0.0_arm64.deb", 5), snap("2026-11-18", DEB, 20), snap("2026-12-20", DEB, 25)], [], START, TODAY);
    expect(line(f, "1.2.0", "deb", "x86_64")?.last30).toBe(5);
  });
});

describe("repository counts", () => {
  it("sums complete days from START_DAY and the window from today-30 to yesterday", () => {
    const f = computeFigures([], [row("2026-11-30", 100), row("2026-12-01", 2), row("2026-12-19", 3), row("2026-12-20", 50)], START, TODAY);
    // 11-30 is before START_DAY; 12-20 is today, so it is outside the window but a stored row still totals.
    expect(line(f, "1.2.0", "deb", "x86_64")).toMatchObject({ total: 55, last30: 5 });
  });

  it("leaves days older than the window out of the window figure only", () => {
    const f = computeFigures([], [row("2026-11-19", 7), row("2026-11-20", 1)], "2026-11-01", TODAY);
    expect(line(f, "1.2.0", "deb", "x86_64")).toMatchObject({ total: 8, last30: 1 });
  });

  it("counts only package managers on 200s and flags sampled rows", () => {
    const f = computeFigures([], [
      row("2026-12-10", 4),
      row("2026-12-10", 99, { userAgent: "curl/8.5.0" }),
      row("2026-12-10", 99, { userAgent: "tililix-check" }),
      row("2026-12-10", 99, { status: 206 }),
      row("2026-12-10", 99, { status: 304 }),
      row("2026-12-10", 99, { status: 404 }),
      row("2026-12-10", 99, { path: "/rpm/x86_64/tililix-1.2.0-1.aarch64.rpm", userAgent: "libdnf" }),
      row("2026-12-10", 2, { userAgent: "libdnf (Fedora Linux 44)", sampleInterval: 2 }),
    ], START, TODAY);
    expect(line(f, "1.2.0", "deb", "x86_64")?.total).toBe(6);
    expect(f.estimated).toBe(true);
  });

  it("does not flag estimates for sampled rows that are not counted", () => {
    const f = computeFigures([], [row("2026-12-10", 1), row("2026-12-10", 9, { userAgent: "curl", sampleInterval: 5 })], START, TODAY);
    expect(f.estimated).toBe(false);
  });
});

describe("combining and ordering", () => {
  it("adds GitHub and repository counts, newest version first, formats in a fixed order", () => {
    const f = computeFigures(
      [snap("2026-12-20", "tililix-1.10.0-aarch64.flatpak", 1), snap("2026-12-20", "tililix-1.9.0-x86_64-linux.tar.zst", 2), snap("2026-12-20", "tililix-1.10.0-1.x86_64.rpm", 3), snap("2026-12-20", "tililix_1.10.0_arm64.deb", 4), snap("2026-12-20", "tililix_1.10.0_amd64.deb", 5)],
      [row("2026-12-10", 6, { path: "/deb/pool/main/t/tililix/tililix_1.10.0_amd64.deb" })],
      START, TODAY,
    );
    expect(f.versions.map((v) => v.version)).toEqual(["1.10.0", "1.9.0"]);
    expect(f.versions[0]!.lines.map((l) => `${l.format}/${l.arch}`)).toEqual(["deb/x86_64", "deb/aarch64", "rpm/x86_64", "flatpak/aarch64"]);
    expect(f.versions[0]).toMatchObject({ total: 1 + 3 + 4 + 5 + 6 });
    expect(line(f, "1.10.0", "deb", "x86_64")?.total).toBe(11);
  });
});
