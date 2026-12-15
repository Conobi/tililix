import { env } from "cloudflare:workers";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { runScheduled } from "../src/scheduled";
import { META_GITHUB_AT, META_REPO_THROUGH_DAY, getMeta, readStoredData } from "../src/store";
import { makeEnv, resetDb } from "./helpers";

const NOW = new Date("2026-12-14T06:00:00.000Z");
const DEB = "/deb/pool/main/t/tililix/tililix_1.1.0_amd64.deb";
const githubOk = () => new Response(JSON.stringify([{ tag_name: "v1.1.0", assets: [{ name: "tililix_1.1.0_amd64.deb", download_count: 8 }] }]));
const analyticsOk = () => new Response(JSON.stringify({ data: { viewer: { zones: [{ httpRequestsAdaptiveGroups: [
  { count: 3, avg: { sampleInterval: 1 }, dimensions: { clientRequestPath: DEB, userAgent: "Debian APT-HTTP/1.3", edgeResponseStatus: 200 } },
] }] } } }));

function route(github: () => Response, analytics: () => Response) {
  return vi.spyOn(globalThis, "fetch").mockImplementation(async (input) => (String(input).startsWith("https://api.github.com/") ? github() : analytics()));
}

beforeEach(async () => {
  await resetDb();
  vi.spyOn(console, "error").mockImplementation(() => {});
});
afterEach(() => vi.restoreAllMocks());

describe("runScheduled", () => {
  it("runs both steps and stamps both meta keys", async () => {
    const spy = route(githubOk, analyticsOk);
    await runScheduled(makeEnv({ START_DAY: "2026-12-12" }), NOW);
    expect(spy).toHaveBeenCalledTimes(3); // 1 GitHub page, 2 analytics days (12-12 and 12-13)
    const data = await readStoredData(env.DB, "2026-12-01");
    expect(data.snapshots).toEqual([{ day: "2026-12-14", asset: "tililix_1.1.0_amd64.deb", downloads: 8 }]);
    expect(data.repo.map((r) => r.day)).toEqual(["2026-12-12", "2026-12-13"]);
    expect(await getMeta(env.DB, META_GITHUB_AT)).toBe("2026-12-14T06:00:00.000Z");
    expect(await getMeta(env.DB, META_REPO_THROUGH_DAY)).toBe("2026-12-13");
  });

  it("still collects the repository counts when GitHub fails, then throws", async () => {
    route(() => new Response("rate limited", { status: 403 }), analyticsOk);
    await expect(runScheduled(makeEnv({ START_DAY: "2026-12-12" }), NOW)).rejects.toThrow(/1 of 2/);
    const data = await readStoredData(env.DB, "2026-12-01");
    expect(data.snapshots).toEqual([]);
    expect(data.repo).toHaveLength(2);
    expect(data.githubAt).toBeNull();
    expect(data.repoThroughDay).toBe("2026-12-13");
  });

  it("still snapshots GitHub when the analytics step fails, then throws", async () => {
    route(githubOk, () => new Response(JSON.stringify({ data: null, errors: [{ message: "quota" }] })));
    await expect(runScheduled(makeEnv({ START_DAY: "2026-12-12" }), NOW)).rejects.toThrow(/1 of 2/);
    const data = await readStoredData(env.DB, "2026-12-01");
    expect(data.snapshots).toHaveLength(1);
    expect(data.repo).toEqual([]);
    expect(data.githubAt).toBe("2026-12-14T06:00:00.000Z");
  });

  it("throws and reports both when both fail", async () => {
    route(() => new Response("", { status: 500 }), () => new Response("", { status: 500 }));
    await expect(runScheduled(makeEnv({ START_DAY: "2026-12-12" }), NOW)).rejects.toThrow(/2 of 2/);
  });

  it.each(["CF_ANALYTICS_TOKEN", "ZONE_TAG", "HOST", "REPO", "START_DAY"] as const)("throws before any request when %s is missing", async (key) => {
    const spy = route(githubOk, analyticsOk);
    await expect(runScheduled(makeEnv({ [key]: undefined }), NOW)).rejects.toThrow(key);
    expect(spy).not.toHaveBeenCalled();
  });

  it("logs failures without the token", async () => {
    const log = vi.spyOn(console, "error").mockImplementation(() => {});
    route(() => new Response("", { status: 500 }), analyticsOk);
    await expect(runScheduled(makeEnv({ START_DAY: "2026-12-12" }), NOW)).rejects.toThrow();
    expect(JSON.stringify(log.mock.calls)).not.toContain("test_token");
  });
});
