import { env } from "cloudflare:workers";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { collectGithub } from "../src/github";
import { readConfig } from "../src/env";
import { getMeta, META_GITHUB_AT, readStoredData } from "../src/store";
import { GITHUB_TOKEN, makeEnv, resetDb } from "./helpers";

const config = readConfig(makeEnv());
const NOW = new Date("2026-12-14T06:00:00.000Z");
const release = (tag: string, assets: Record<string, number>) => ({
  tag_name: tag,
  assets: Object.entries(assets).map(([name, download_count]) => ({ name, download_count })),
});
const json = (body: unknown, init: ResponseInit = {}) => new Response(JSON.stringify(body), { status: 200, ...init });
const base = "https://api.github.com/repos/Conobi/tililix/releases?per_page=100";

beforeEach(resetDb);
afterEach(() => vi.restoreAllMocks());

describe("collectGithub", () => {
  it("requests the releases unauthenticated with the documented headers and stores a snapshot", async () => {
    const spy = vi.spyOn(globalThis, "fetch").mockResolvedValue(json([release("v1.1.0", { "tililix_1.1.0_amd64.deb": 12, SHA256SUMS: 3 })]));
    await collectGithub(env.DB, config, NOW);
    expect(spy).toHaveBeenCalledTimes(1);
    const [url, init] = spy.mock.calls[0]!;
    expect(url).toBe(base);
    expect(init?.headers).toEqual({ "User-Agent": "tililix-stats", Accept: "application/vnd.github+json" });
    const data = await readStoredData(env.DB, "2026-12-01");
    expect(data.snapshots).toEqual([
      { day: "2026-12-14", asset: "tililix_1.1.0_amd64.deb", downloads: 12 },
      { day: "2026-12-14", asset: "SHA256SUMS", downloads: 3 },
    ]);
    expect(data.githubAt).toBe("2026-12-14T06:00:00.000Z");
  });

  it("sends the GitHub token as a Bearer header when one is configured", async () => {
    const spy = vi.spyOn(globalThis, "fetch").mockResolvedValue(json([release("v1", { a: 1 })]));
    await collectGithub(env.DB, readConfig(makeEnv({ GITHUB_TOKEN })), NOW);
    expect(spy.mock.calls[0]![1]?.headers).toEqual({
      "User-Agent": "tililix-stats",
      Accept: "application/vnd.github+json",
      Authorization: `Bearer ${GITHUB_TOKEN}`,
    });
  });

  it("explains a refused request with GitHub's message and remaining quota, never the token", async () => {
    vi.spyOn(globalThis, "fetch").mockResolvedValue(
      json({ message: "API rate limit exceeded for 2a06:98c0:3600::103." }, { status: 403, headers: { "x-ratelimit-remaining": "0" } }),
    );
    const failure = collectGithub(env.DB, readConfig(makeEnv({ GITHUB_TOKEN })), NOW);
    await expect(failure).rejects.toThrow("GitHub releases: HTTP 403 (rate limit remaining 0): API rate limit exceeded for 2a06:98c0:3600::103.");
    await expect(failure).rejects.not.toThrow(GITHUB_TOKEN);
  });

  it("cuts GitHub's error message to 200 characters", async () => {
    vi.spyOn(globalThis, "fetch").mockResolvedValue(json({ message: "x".repeat(500) }, { status: 403 }));
    await expect(collectGithub(env.DB, config, NOW)).rejects.toThrow(new RegExp(`^GitHub releases: HTTP 403: x{200}$`));
  });

  it("follows Link rel=next pages", async () => {
    const page2 = `${base}&page=2`;
    const page3 = `${base}&page=3`;
    const spy = vi.spyOn(globalThis, "fetch")
      .mockResolvedValueOnce(json([release("v3", { a: 1 })], { headers: { Link: `<${page2}>; rel="next", <${base}&page=3>; rel="last"` } }))
      .mockResolvedValueOnce(json([release("v2", { b: 2 })], { headers: { Link: `<${page3}>; rel="next"` } }))
      .mockResolvedValueOnce(json([release("v1", { c: 3 })]));
    await collectGithub(env.DB, config, NOW);
    expect(spy.mock.calls.map((c) => c[0])).toEqual([base, page2, page3]);
    expect((await readStoredData(env.DB, "2026-12-01")).snapshots.map((s) => s.asset).sort()).toEqual(["a", "b", "c"]);
  });

  it("stops after ten pages and writes nothing when a next page is still pending", async () => {
    const spy = vi.spyOn(globalThis, "fetch").mockImplementation(async () => json([release("v1", { a: 1 })], { headers: { Link: `<${base}&page=2>; rel="next"` } }));
    await expect(collectGithub(env.DB, config, NOW)).rejects.toThrow(/more than 10 pages/);
    expect(spy).toHaveBeenCalledTimes(10);
    expect(await readStoredData(env.DB, "2026-12-01")).toEqual({ snapshots: [], repo: [], githubAt: null, repoThroughDay: null });
  });

  it("accepts exactly ten pages when the last has no next link", async () => {
    let n = 0;
    const spy = vi.spyOn(globalThis, "fetch").mockImplementation(async () => json([release("v1", { [`a${++n}`]: 1 })], n < 10 ? { headers: { Link: `<${base}&page=${n + 1}>; rel="next"` } } : {}));
    await collectGithub(env.DB, config, NOW);
    expect(spy).toHaveBeenCalledTimes(10);
  });

  it("refuses a next link that leaves the releases endpoint", async () => {
    const spy = vi.spyOn(globalThis, "fetch").mockResolvedValue(json([], { headers: { Link: '<https://evil.example/x>; rel="next"' } }));
    await expect(collectGithub(env.DB, config, NOW)).rejects.toThrow(/next link/);
    expect(spy).toHaveBeenCalledTimes(1);
    expect(await getMeta(env.DB, META_GITHUB_AT)).toBeNull();
  });

  it.each([
    ["a non-2xx response", () => new Response("rate limited", { status: 403 })],
    ["a 304", () => new Response(null, { status: 304 })],
    ["unparsable JSON", () => new Response("<html>", { status: 200 })],
    ["a non-array body", () => json({ message: "Not Found" })],
    ["a release without tag_name", () => json([{ assets: [] }])],
    ["a release without assets", () => json([{ tag_name: "v1" }])],
    ["an asset with a negative count", () => json([release("v1", { a: -1 })])],
    ["an asset with a fractional count", () => json([release("v1", { a: 1.5 })])],
    ["an asset with a string count", () => json([{ tag_name: "v1", assets: [{ name: "a", download_count: "5" }] }])],
  ])("fails and writes nothing on %s", async (_label, respond) => {
    vi.spyOn(globalThis, "fetch").mockImplementation(async () => respond());
    await expect(collectGithub(env.DB, config, NOW)).rejects.toThrow();
    expect(await readStoredData(env.DB, "2026-12-01")).toEqual({ snapshots: [], repo: [], githubAt: null, repoThroughDay: null });
  });

  it("fails and writes nothing when a later page is bad", async () => {
    vi.spyOn(globalThis, "fetch")
      .mockResolvedValueOnce(json([release("v2", { a: 1 })], { headers: { Link: `<${base}&page=2>; rel="next"` } }))
      .mockResolvedValueOnce(new Response("boom", { status: 500 }));
    await expect(collectGithub(env.DB, config, NOW)).rejects.toThrow(/HTTP 500/);
    expect((await readStoredData(env.DB, "2026-12-01")).snapshots).toEqual([]);
  });

  it("overwrites the same day on a rerun", async () => {
    const spy = vi.spyOn(globalThis, "fetch");
    spy.mockResolvedValueOnce(json([release("v1", { a: 1 })])).mockResolvedValueOnce(json([release("v1", { a: 9 })]));
    await collectGithub(env.DB, config, NOW);
    await collectGithub(env.DB, config, new Date("2026-12-14T12:00:00.000Z"));
    const data = await readStoredData(env.DB, "2026-12-01");
    expect(data.snapshots).toEqual([{ day: "2026-12-14", asset: "a", downloads: 9 }]);
    expect(data.githubAt).toBe("2026-12-14T12:00:00.000Z");
  });
});
