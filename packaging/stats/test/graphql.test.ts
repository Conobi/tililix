import { env } from "cloudflare:workers";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { readConfig } from "../src/env";
import { collectRepo, fetchRepoDay, ROW_LIMIT } from "../src/graphql";
import { getMeta, META_REPO_THROUGH_DAY, readStoredData } from "../src/store";
import { makeEnv, resetDb, TOKEN, ZONE } from "./helpers";

const config = readConfig(makeEnv({ START_DAY: "2026-12-01" }));
const DEB = "/deb/pool/main/t/tililix/tililix_1.1.0_amd64.deb";

const group = (path: string, userAgent: string, status: number, count: number, sampleInterval = 1) => ({
  count, avg: { sampleInterval }, dimensions: { clientRequestPath: path, userAgent, edgeResponseStatus: status },
});
const answer = (groups: unknown[]) => new Response(JSON.stringify({ data: { viewer: { zones: [{ httpRequestsAdaptiveGroups: groups }] } }, errors: null }));
const bodyOf = (call: unknown[]) => JSON.parse((call[1] as RequestInit).body as string) as { query: string; variables: Record<string, string> };

beforeEach(resetDb);
afterEach(() => vi.restoreAllMocks());

describe("fetchRepoDay", () => {
  it("posts the verified query for one UTC day with the read-only token", async () => {
    const spy = vi.spyOn(globalThis, "fetch").mockResolvedValue(answer([group(DEB, "Debian APT-HTTP/1.3 (3.0.4)", 200, 4, 1)]));
    const rows = await fetchRepoDay(config, "2026-12-13");
    expect(rows).toEqual([{ path: DEB, userAgent: "Debian APT-HTTP/1.3 (3.0.4)", status: 200, requests: 4, sampleInterval: 1 }]);
    const [url, init] = spy.mock.calls[0]!;
    expect(url).toBe("https://api.cloudflare.com/client/v4/graphql");
    expect(init?.method).toBe("POST");
    expect(init?.headers).toEqual({ Authorization: `Bearer ${TOKEN}`, "Content-Type": "application/json" });
    const { query, variables } = bodyOf(spy.mock.calls[0]!);
    expect(variables).toEqual({ zone: ZONE, host: "tililix.cono.bi", since: "2026-12-13T00:00:00Z", until: "2026-12-14T00:00:00Z" });
    expect(query).toContain("httpRequestsAdaptiveGroups(limit: 10000");
    expect(query).toContain('requestSource: "eyeball"');
    expect(query).toContain('clientRequestHTTPMethodName: "GET"');
    expect(query).toContain("edgeResponseStatus: 200");
    expect(query).toContain("dimensions { clientRequestPath userAgent edgeResponseStatus }");
    expect(query).toContain('clientRequestPath_like: "/deb/pool/%"');
    expect(query).toContain('clientRequestPath_like: "/rpm/%.rpm"');
    expect(query).not.toContain(TOKEN);
  });

  it("rolls the day over month and year ends", async () => {
    const spy = vi.spyOn(globalThis, "fetch").mockResolvedValue(answer([]));
    await fetchRepoDay(config, "2026-12-31");
    expect(bodyOf(spy.mock.calls[0]!).variables).toMatchObject({ since: "2026-12-31T00:00:00Z", until: "2027-01-01T00:00:00Z" });
  });

  it("returns an empty day as no rows", async () => {
    vi.spyOn(globalThis, "fetch").mockResolvedValue(answer([]));
    expect(await fetchRepoDay(config, "2026-12-13")).toEqual([]);
  });

  it("accepts a result one row under the limit and refuses one of exactly the limit", async () => {
    const rows = (n: number) => Array.from({ length: n }, (_, i) => group(`/deb/pool/${i}`, "ua", 200, 1));
    vi.spyOn(globalThis, "fetch").mockImplementationOnce(async () => answer(rows(ROW_LIMIT - 1)));
    expect(await fetchRepoDay(config, "2026-12-13")).toHaveLength(ROW_LIMIT - 1);
    vi.spyOn(globalThis, "fetch").mockImplementationOnce(async () => answer(rows(ROW_LIMIT)));
    await expect(fetchRepoDay(config, "2026-12-13")).rejects.toThrow(/truncated/);
  });

  it.each([
    ["a non-2xx response", () => new Response("denied", { status: 403 })],
    ["a 500", () => new Response("", { status: 500 })],
    ["GraphQL errors inside an HTTP 200", () => new Response(JSON.stringify({ data: null, errors: [{ message: "quota" }] }))],
    ["GraphQL errors next to data", () => new Response(JSON.stringify({ data: { viewer: { zones: [{ httpRequestsAdaptiveGroups: [] }] } }, errors: [{ message: "partial" }] }))],
    ["unparsable JSON", () => new Response("<html>")],
    ["a non-object body", () => new Response("[]")],
    ["no zones", () => new Response(JSON.stringify({ data: { viewer: { zones: [] } } }))],
    ["two zones", () => new Response(JSON.stringify({ data: { viewer: { zones: [{ httpRequestsAdaptiveGroups: [] }, { httpRequestsAdaptiveGroups: [] }] } } }))],
    ["null data", () => new Response(JSON.stringify({ data: null }))],
    ["a negative count", () => answer([group(DEB, "ua", 200, -1)])],
    ["a fractional count", () => answer([group(DEB, "ua", 200, 1.5)])],
    ["a sample interval below 1", () => answer([group(DEB, "ua", 200, 1, 0)])],
    ["a missing sample interval", () => answer([{ count: 1, avg: {}, dimensions: { clientRequestPath: DEB, userAgent: "ua", edgeResponseStatus: 200 } }])],
    ["a string status", () => answer([{ count: 1, avg: { sampleInterval: 1 }, dimensions: { clientRequestPath: DEB, userAgent: "ua", edgeResponseStatus: "200" } }])],
    ["a missing user agent", () => answer([{ count: 1, avg: { sampleInterval: 1 }, dimensions: { clientRequestPath: DEB, edgeResponseStatus: 200 } }])],
  ])("throws on %s", async (_label, respond) => {
    vi.spyOn(globalThis, "fetch").mockImplementation(async () => respond());
    await expect(fetchRepoDay(config, "2026-12-13")).rejects.toThrow();
  });

  it("names the first GraphQL error, truncated to 200 characters", async () => {
    vi.spyOn(globalThis, "fetch").mockImplementation(async () => new Response(JSON.stringify({ data: null, errors: [{ message: "quota exceeded" }, { message: "second" }] })));
    await expect(fetchRepoDay(config, "2026-12-13")).rejects.toThrow("GraphQL errors: quota exceeded");
    vi.spyOn(globalThis, "fetch").mockImplementation(async () => new Response(JSON.stringify({ data: null, errors: [{ message: "x".repeat(500) }] })));
    await expect(fetchRepoDay(config, "2026-12-13")).rejects.toThrow(new RegExp(`^analytics: GraphQL errors: x{200}$`));
    vi.spyOn(globalThis, "fetch").mockImplementation(async () => new Response(JSON.stringify({ data: null, errors: [42] })));
    await expect(fetchRepoDay(config, "2026-12-13")).rejects.toThrow(/^analytics: GraphQL errors$/);
  });

  it("never puts the token in an error", async () => {
    vi.spyOn(globalThis, "fetch").mockResolvedValue(new Response(`bad ${TOKEN}`, { status: 401 }));
    await expect(fetchRepoDay(config, "2026-12-13")).rejects.not.toThrow(new RegExp(TOKEN));
  });
});

describe("collectRepo", () => {
  const NOW = new Date("2026-12-14T06:00:00.000Z");

  it("fetches the complete days in the window, stores them and advances repo_through_day", async () => {
    const spy = vi.spyOn(globalThis, "fetch").mockImplementation(async () => answer([group(DEB, "Debian APT-HTTP/1.3", 200, 2)]));
    await collectRepo(env.DB, config, NOW);
    // START_DAY 2026-12-01, today 2026-12-14: days 12-07 .. 12-13.
    expect(spy.mock.calls.map((c) => bodyOf(c).variables.since)).toEqual([
      "2026-12-07T00:00:00Z", "2026-12-08T00:00:00Z", "2026-12-09T00:00:00Z", "2026-12-10T00:00:00Z",
      "2026-12-11T00:00:00Z", "2026-12-12T00:00:00Z", "2026-12-13T00:00:00Z",
    ]);
    expect((await readStoredData(env.DB, "2026-12-01")).repo).toHaveLength(7);
    // 12-07 does not follow START_DAY directly (a gap of 12-01..12-06), so the frontier stays put.
    expect(await getMeta(env.DB, META_REPO_THROUGH_DAY)).toBeNull();
  });

  it("starts at START_DAY when it is inside the window and walks the frontier forward", async () => {
    const cfg = readConfig(makeEnv({ START_DAY: "2026-12-10" }));
    const spy = vi.spyOn(globalThis, "fetch").mockImplementation(async () => answer([]));
    await collectRepo(env.DB, cfg, NOW);
    expect(spy).toHaveBeenCalledTimes(4);
    expect(bodyOf(spy.mock.calls[0]!).variables.since).toBe("2026-12-10T00:00:00Z");
    expect(await getMeta(env.DB, META_REPO_THROUGH_DAY)).toBe("2026-12-13");
  });

  it("fetches nothing on the deployment day itself", async () => {
    const cfg = readConfig(makeEnv({ START_DAY: "2026-12-14" }));
    const spy = vi.spyOn(globalThis, "fetch");
    await collectRepo(env.DB, cfg, NOW);
    expect(spy).not.toHaveBeenCalled();
  });

  it("is idempotent: refetching a day replaces its rows", async () => {
    const cfg = readConfig(makeEnv({ START_DAY: "2026-12-13" }));
    const spy = vi.spyOn(globalThis, "fetch");
    spy.mockResolvedValueOnce(answer([group(DEB, "Debian APT-HTTP/1.3", 200, 2), group(DEB, "curl", 200, 5)]));
    await collectRepo(env.DB, cfg, NOW);
    spy.mockResolvedValueOnce(answer([group(DEB, "Debian APT-HTTP/1.3", 200, 3)]));
    await collectRepo(env.DB, cfg, NOW);
    const rows = (await readStoredData(env.DB, "2026-12-01")).repo;
    expect(rows).toEqual([{ day: "2026-12-13", path: DEB, userAgent: "Debian APT-HTTP/1.3", status: 200, requests: 3, sampleInterval: 1 }]);
    expect(await getMeta(env.DB, META_REPO_THROUGH_DAY)).toBe("2026-12-13");
  });

  it("skips a failed day, keeps the others, holds the frontier, and throws naming the day", async () => {
    const cfg = readConfig(makeEnv({ START_DAY: "2026-12-11" }));
    vi.spyOn(globalThis, "fetch").mockImplementation(async (_url, init) => {
      const since = (JSON.parse((init as RequestInit).body as string) as { variables: { since: string } }).variables.since;
      return since.startsWith("2026-12-12") ? new Response("nope", { status: 500 }) : answer([group(DEB, "Debian APT-HTTP/1.3", 200, 1)]);
    });
    await expect(collectRepo(env.DB, cfg, NOW)).rejects.toThrow(/2026-12-12: analytics: HTTP 500/);
    const data = await readStoredData(env.DB, "2026-12-01");
    expect(data.repo.map((r) => r.day).sort()).toEqual(["2026-12-11", "2026-12-13"]);
    expect(data.repoThroughDay).toBe("2026-12-11");
  });

  it("recovers the gap on the next run and moves the frontier past it", async () => {
    const cfg = readConfig(makeEnv({ START_DAY: "2026-12-11" }));
    const spy = vi.spyOn(globalThis, "fetch");
    spy.mockResolvedValueOnce(answer([])).mockResolvedValueOnce(new Response("", { status: 500 })).mockResolvedValueOnce(answer([]));
    await expect(collectRepo(env.DB, cfg, NOW)).rejects.toThrow();
    spy.mockImplementation(async () => answer([]));
    await collectRepo(env.DB, cfg, NOW);
    expect(await getMeta(env.DB, META_REPO_THROUGH_DAY)).toBe("2026-12-13");
  });

  it("writes nothing for a truncated or GraphQL-error day", async () => {
    const cfg = readConfig(makeEnv({ START_DAY: "2026-12-13" }));
    vi.spyOn(globalThis, "fetch").mockResolvedValue(new Response(JSON.stringify({ data: null, errors: [{ message: "x" }] })));
    await expect(collectRepo(env.DB, cfg, NOW)).rejects.toThrow(/GraphQL errors/);
    expect(await readStoredData(env.DB, "2026-12-01")).toEqual({ snapshots: [], repo: [], githubAt: null, repoThroughDay: null });
  });

  it("keeps hostile paths and user agents as stored data", async () => {
    const cfg = readConfig(makeEnv({ START_DAY: "2026-12-13" }));
    const hostile = `<script>alert(1)</script>"'${"x".repeat(10_000)}`;
    vi.spyOn(globalThis, "fetch").mockResolvedValue(answer([group(`/deb/pool/${hostile}`, hostile, 200, 1)]));
    await collectRepo(env.DB, cfg, NOW);
    const rows = (await readStoredData(env.DB, "2026-12-01")).repo;
    expect(rows[0]!.userAgent).toBe(hostile);
  });
});
