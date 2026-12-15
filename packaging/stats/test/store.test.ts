import { env } from "cloudflare:workers";
import { beforeEach, describe, expect, it } from "vitest";
import { getMeta, META_GITHUB_AT, META_REPO_THROUGH_DAY, readStoredData, replaceRepoDay, writeGithubSnapshot } from "../src/store";
import { resetDb } from "./helpers";

beforeEach(resetDb);

const count = async (table: string) => (await env.DB.prepare(`SELECT count(*) AS n FROM ${table}`).first<{ n: number }>())!.n;
const rowOf = (path: string, requests = 1) => ({ path, userAgent: "Debian APT-HTTP/1.3", status: 200, requests, sampleInterval: 1 });

describe("writeGithubSnapshot", () => {
  it("upserts one row per asset and stamps github_at", async () => {
    await writeGithubSnapshot(env.DB, "2026-12-14", [{ tag: "v1", asset: "a", downloads: 3 }, { tag: "v1", asset: "b", downloads: 4 }], "2026-12-14T06:00:00.000Z");
    expect(await count("github_snapshot")).toBe(2);
    expect(await getMeta(env.DB, META_GITHUB_AT)).toBe("2026-12-14T06:00:00.000Z");
  });

  it("overwrites the same day and keeps other days", async () => {
    await writeGithubSnapshot(env.DB, "2026-12-13", [{ tag: "v1", asset: "a", downloads: 1 }], "t1");
    await writeGithubSnapshot(env.DB, "2026-12-14", [{ tag: "v1", asset: "a", downloads: 2 }], "t2");
    await writeGithubSnapshot(env.DB, "2026-12-14", [{ tag: "v1", asset: "a", downloads: 5 }], "t3");
    const data = await readStoredData(env.DB, "2026-12-01");
    expect(data.snapshots).toEqual([{ day: "2026-12-13", asset: "a", downloads: 1 }, { day: "2026-12-14", asset: "a", downloads: 5 }]);
    expect(data.githubAt).toBe("t3");
  });

  it("splits many rows into statements under the parameter limit", async () => {
    const counts = Array.from({ length: 250 }, (_, i) => ({ tag: "v1", asset: `asset-${i}`, downloads: i }));
    await writeGithubSnapshot(env.DB, "2026-12-14", counts, "t");
    expect(await count("github_snapshot")).toBe(250);
  });

  it("stores hostile strings as data, not SQL", async () => {
    await writeGithubSnapshot(env.DB, "2026-12-14", [{ tag: "v1", asset: "x'); DROP TABLE meta;--", downloads: 1 }], "t");
    expect(await count("github_snapshot")).toBe(1);
    expect(await count("meta")).toBe(1);
  });

  it("writes nothing when the batch fails", async () => {
    await expect(writeGithubSnapshot(env.DB, "2026-12-14", [{ tag: "v1", asset: "a", downloads: 1 }, { tag: "v1", asset: "b", downloads: Number.NaN }], "t")).rejects.toThrow();
    expect(await count("github_snapshot")).toBe(0);
    expect(await getMeta(env.DB, META_GITHUB_AT)).toBeNull();
  });
});

describe("replaceRepoDay", () => {
  it("replaces a day, leaves others, and is idempotent", async () => {
    await replaceRepoDay(env.DB, "2026-12-13", [rowOf("/p1")], null);
    await replaceRepoDay(env.DB, "2026-12-14", [rowOf("/p1"), rowOf("/p2")], null);
    await replaceRepoDay(env.DB, "2026-12-14", [rowOf("/p3", 7)], null);
    const data = await readStoredData(env.DB, "2026-12-01");
    expect(data.repo.map((r) => `${r.day} ${r.path} ${r.requests}`).sort()).toEqual(["2026-12-13 /p1 1", "2026-12-14 /p3 7"]);
    expect(data.repoThroughDay).toBeNull();
  });

  it("moves repo_through_day in the same batch, and an empty day clears the old rows", async () => {
    await replaceRepoDay(env.DB, "2026-12-14", [rowOf("/p1")], "2026-12-14");
    await replaceRepoDay(env.DB, "2026-12-14", [], "2026-12-14");
    expect(await count("repo_daily")).toBe(0);
    expect(await getMeta(env.DB, META_REPO_THROUGH_DAY)).toBe("2026-12-14");
  });

  it("keeps 10 KB paths and user agents verbatim", async () => {
    const big = "<script>".repeat(1500);
    await replaceRepoDay(env.DB, "2026-12-14", [{ path: big, userAgent: big, status: 200, requests: 1, sampleInterval: 1 }], null);
    const data = await readStoredData(env.DB, "2026-12-01");
    expect(data.repo[0]!.path).toBe(big);
    expect(data.repo[0]!.userAgent).toBe(big);
  });

  it("writes nothing for the day when a row is invalid", async () => {
    await replaceRepoDay(env.DB, "2026-12-14", [rowOf("/old")], null);
    await expect(replaceRepoDay(env.DB, "2026-12-14", [rowOf("/dup"), rowOf("/dup")], "2026-12-14")).rejects.toThrow();
    const data = await readStoredData(env.DB, "2026-12-01");
    expect(data.repo.map((r) => r.path)).toEqual(["/old"]);
    expect(data.repoThroughDay).toBeNull();
  });
});

describe("readStoredData", () => {
  it("reads nothing from an empty database", async () => {
    expect(await readStoredData(env.DB, "2026-12-01")).toEqual({ snapshots: [], repo: [], githubAt: null, repoThroughDay: null });
  });

  it("skips days before START_DAY and non-200 rows", async () => {
    await replaceRepoDay(env.DB, "2026-11-30", [rowOf("/p")], null);
    await replaceRepoDay(env.DB, "2026-12-02", [rowOf("/p"), { ...rowOf("/q"), status: 206 }], null);
    const data = await readStoredData(env.DB, "2026-12-01");
    expect(data.repo.map((r) => r.path)).toEqual(["/p"]);
  });
});
