import { createExecutionContext, createScheduledController, waitOnExecutionContext } from "cloudflare:test";
import { env } from "cloudflare:workers";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import worker from "../src/index";
import { readStoredData } from "../src/store";
import { makeEnv, resetDb } from "./helpers";

beforeEach(resetDb);
afterEach(() => vi.restoreAllMocks());

it("wires scheduled() to the collection at the scheduled time", async () => {
  vi.spyOn(globalThis, "fetch").mockImplementation(async (input) =>
    String(input).startsWith("https://api.github.com/")
      ? new Response(JSON.stringify([{ tag_name: "v1", assets: [{ name: "tililix_1.0.0_amd64.deb", download_count: 2 }] }]))
      : new Response(JSON.stringify({ data: { viewer: { zones: [{ httpRequestsAdaptiveGroups: [] }] } } })),
  );
  const ctx = createExecutionContext();
  await worker.scheduled(createScheduledController({ scheduledTime: new Date("2026-12-14T06:00:00.000Z") }), makeEnv(), ctx);
  await waitOnExecutionContext(ctx);
  expect((await readStoredData(env.DB, "2026-12-01")).snapshots).toEqual([{ day: "2026-12-14", asset: "tililix_1.0.0_amd64.deb", downloads: 2 }]);
});

it("wires fetch() to the handler", async () => {
  const ctx = createExecutionContext();
  const res = await worker.fetch(new Request("https://tililix.cono.bi/stats/badge.json"), makeEnv(), ctx);
  await waitOnExecutionContext(ctx);
  expect(res.status).toBe(200);
});
