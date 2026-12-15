import { env } from "cloudflare:workers";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { handleRequest } from "../src/handler";
import { replaceRepoDay, writeGithubSnapshot } from "../src/store";
import { makeEnv, resetDb } from "./helpers";

const NOW = new Date("2026-12-20T10:00:00.000Z");
const URL_BASE = "https://tililix.cono.bi";
const get = (path: string, init: RequestInit = {}) => handleRequest(new Request(`${URL_BASE}${path}`, init), makeEnv(), NOW);
const DEB_PATH = "/deb/pool/main/t/tililix/tililix_1.2.0_amd64.deb";

async function seed() {
  await writeGithubSnapshot(env.DB, "2026-12-01", [{ tag: "v1.2.0", asset: "tililix_1.2.0_amd64.deb", downloads: 10 }], "2026-12-01T00:00:00.000Z");
  await writeGithubSnapshot(env.DB, "2026-12-20", [{ tag: "v1.2.0", asset: "tililix_1.2.0_amd64.deb", downloads: 1000 }, { tag: "v1.2.0", asset: "SHA256SUMS", downloads: 500 }], "2026-12-20T06:00:00.000Z");
  await replaceRepoDay(env.DB, "2026-12-10", [
    { path: DEB_PATH, userAgent: "Debian APT-HTTP/1.3 (3.0.4)", status: 200, requests: 234, sampleInterval: 1 },
    { path: DEB_PATH, userAgent: "curl/8.5.0", status: 200, requests: 9999, sampleInterval: 1 },
  ], "2026-12-10");
}

beforeEach(resetDb);
afterEach(() => vi.restoreAllMocks());

describe("routing", () => {
  it.each(["/stats", "/stats/badge.json", "/stats.json"])("serves %s", async (path) => {
    expect((await get(path)).status).toBe(200);
  });

  it.each(["/statsx", "/stats/", "/stats/badge", "/stats/badge.json/", "/stats.json/x", "/stats/../deb/x", "/", "/stats%2Fbadge.json", "/STATS", "/stats.JSON", "/stats/other"])("answers 404 for %s", async (path) => {
    const res = await get(path);
    expect(res.status).toBe(404);
    expect(await res.text()).toBe("");
    expect(res.headers.get("X-Content-Type-Options")).toBe("nosniff");
  });

  it.each(["POST", "PUT", "DELETE", "PATCH", "OPTIONS"])("answers 405 with Allow for %s", async (method) => {
    const res = await get("/stats", { method });
    expect(res.status).toBe(405);
    expect(res.headers.get("Allow")).toBe("GET, HEAD");
  });

  it("ignores the query string", async () => {
    expect((await get("/stats/badge.json?x=<script>")).status).toBe(200);
  });
});

describe("figures served", () => {
  it("serves the badge with the exact Shields shape on an empty database", async () => {
    const res = await get("/stats/badge.json");
    expect(res.headers.get("Content-Type")).toBe("application/json; charset=utf-8");
    expect(await res.text()).toBe('{"schemaVersion":1,"label":"/month","message":"0","style":"flat-square","labelColor":"282E37","color":"b4e1fd","logoSvg":"<svg xmlns=\\"http://www.w3.org/2000/svg\\" viewBox=\\"0 0 24 24\\" fill=\\"none\\" stroke=\\"#F0F9FF\\" stroke-width=\\"2\\" stroke-linecap=\\"round\\" stroke-linejoin=\\"round\\"><path d=\\"M4 17v2a2 2 0 0 0 2 2h12a2 2 0 0 0 2 -2v-2\\"/><path d=\\"M7 11l5 5l5 -5\\"/><path d=\\"M12 4l0 12\\"/></svg>"}');
  });

  it("counts GitHub growth and package-manager downloads, never curl or non-packages", async () => {
    await seed();
    // GitHub grew 990 since its first snapshot; apt fetched 234; curl and SHA256SUMS do not count.
    const badge = JSON.parse(await (await get("/stats/badge.json")).text()) as { message: string };
    expect(badge.message).toBe("1,224");
    const json = JSON.parse(await (await get("/stats.json")).text()) as { last30: number; versions: { version: string; total: number }[] };
    expect(json.last30).toBe(1224);
    expect(json.versions).toEqual([expect.objectContaining({ version: "1.2.0", total: 1234 })]);
  });

  it("keeps serving the last numbers when the data is stale", async () => {
    await seed();
    const stale = await handleRequest(new Request(`${URL_BASE}/stats/badge.json`), makeEnv(), new Date("2026-12-25T10:00:00.000Z"));
    expect(stale.status).toBe(200);
  });

  it("renders the page with the footer and the CSP", async () => {
    await seed();
    const res = await get("/stats");
    expect(res.headers.get("Content-Type")).toBe("text/html; charset=utf-8");
    expect(res.headers.get("Content-Security-Policy")).toBe("default-src 'none'; style-src 'unsafe-inline'");
    const html = await res.text();
    expect(html).toContain("<h2>1.2.0</h2>");
    expect(html).toContain("Repository counts since 2026-12-01. GitHub counts updated 2026-12-20T06:00:00.000Z; repository counts through 2026-12-10.");
    expect(html).not.toContain("SHA256SUMS");
    expect(html).not.toContain("9999");
  });

  it("never renders hostile stored paths and user agents", async () => {
    const hostile = `<script>alert(1)</script>${"x".repeat(10_000)}`;
    await replaceRepoDay(env.DB, "2026-12-10", [
      { path: `/deb/pool/${hostile}`, userAgent: `Debian APT-HTTP/1.3 ${hostile}`, status: 200, requests: 5, sampleInterval: 1 },
      { path: DEB_PATH, userAgent: hostile, status: 200, requests: 5, sampleInterval: 1 },
      { path: `../${DEB_PATH}`, userAgent: "Debian APT-HTTP/1.3", status: 200, requests: 5, sampleInterval: 1 },
    ], null);
    await writeGithubSnapshot(env.DB, "2026-12-20", [{ tag: "<b>", asset: `<img src=x onerror=1>${hostile}`, downloads: 5 }], "t");
    const html = await (await get("/stats")).text();
    expect(html).not.toContain("<script>");
    expect(html).not.toContain("<img");
    expect(html).not.toContain("xxxx");
    expect(html).toContain("<strong>0</strong>");
  });
});

describe("headers and HEAD", () => {
  it.each(["/stats", "/stats/badge.json", "/stats.json", "/statsx"])("%s carries the cache and nosniff headers", async (path) => {
    const res = await get(path);
    expect(res.headers.get("Cache-Control")).toBe("public, max-age=3600");
    expect(res.headers.get("X-Content-Type-Options")).toBe("nosniff");
  });

  it.each(["/stats", "/stats/badge.json", "/stats.json"])("HEAD %s returns GET's headers and no body", async (path) => {
    await seed();
    const getRes = await get(path);
    const head = await get(path, { method: "HEAD" });
    expect(head.status).toBe(200);
    expect(await head.text()).toBe("");
    for (const name of ["Content-Type", "Cache-Control", "X-Content-Type-Options", "Content-Security-Policy"]) {
      expect(head.headers.get(name)).toBe(getRes.headers.get(name));
    }
  });
});

describe("failures", () => {
  it.each(["CF_ANALYTICS_TOKEN", "ZONE_TAG", "HOST", "REPO", "START_DAY"] as const)("answers 500 without a body when %s is missing", async (key) => {
    for (const path of ["/stats", "/stats/badge.json", "/stats.json"]) {
      const res = await handleRequest(new Request(`${URL_BASE}${path}`), makeEnv({ [key]: undefined }), NOW);
      expect(res.status).toBe(500);
      expect(await res.text()).toBe("");
      expect(res.headers.get("Cache-Control")).toBe("no-store");
    }
  });

  it("answers 500 without a body when the database fails", async () => {
    const broken = { prepare() { throw new Error("db down"); }, batch() { throw new Error("db down"); } } as unknown as D1Database;
    const res = await handleRequest(new Request(`${URL_BASE}/stats`), makeEnv({ DB: broken }), NOW);
    expect(res.status).toBe(500);
    expect(await res.text()).toBe("");
  });

  it("logs only the error message when the database fails", async () => {
    const log = vi.spyOn(console, "error").mockImplementation(() => {});
    const broken = { prepare() { throw new Error("db down"); }, batch() { throw new Error("db down"); } } as unknown as D1Database;
    await handleRequest(new Request(`${URL_BASE}/stats`), makeEnv({ DB: broken }), NOW);
    expect(log.mock.calls).toEqual([["db down"]]);
  });
});
