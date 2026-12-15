import { describe, expect, it } from "vitest";
import builder from "../../repos/tililix_repo.py?raw";
import repoFile from "../../repos/tililix.repo?raw";
import sourcesFile from "../../repos/tililix.sources?raw";
import wrangler from "../wrangler.jsonc?raw";

describe("route versus the repository layout", () => {
  const SERVED = ["/deb/", "/rpm/", "/gpg.key", "/tililix.sources", "/tililix.repo"];

  it("keeps the layout constants this test reasons about true", () => {
    expect(builder).toContain('tree / "deb"');
    expect(builder).toContain('tree / "rpm"');
    expect(sourcesFile).toContain("URIs: https://tililix.cono.bi/deb");
    expect(repoFile).toContain("baseurl=https://tililix.cono.bi/rpm/$basearch");
    expect(repoFile).toContain("gpgkey=https://tililix.cono.bi/gpg.key");
  });

  it("has no apt or dnf path under /stats", () => {
    for (const path of SERVED) expect(path.startsWith("/stats")).toBe(false);
  });

  it("binds /stats* as a route on the zone, never a Custom Domain, with the six-hourly cron", () => {
    const config = JSON.parse(wrangler) as { routes: Record<string, unknown>[]; triggers: { crons: string[] }; workers_dev: boolean };
    expect(config.routes).toEqual([{ pattern: "tililix.cono.bi/stats*", zone_name: "cono.bi" }]);
    expect(config.triggers.crons).toEqual(["0 */6 * * *"]);
    expect(config.workers_dev).toBe(false);
  });
});
