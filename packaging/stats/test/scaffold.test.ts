import { env } from "cloudflare:workers";
import { expect, it } from "vitest";

it("applies the migrations to a local D1", async () => {
  const { results } = await env.DB.prepare("SELECT name FROM sqlite_master WHERE type = 'table' ORDER BY name").all<{ name: string }>();
  const names = results.map((r) => r.name);
  expect(names).toEqual(expect.arrayContaining(["github_snapshot", "meta", "repo_daily"]));
});
