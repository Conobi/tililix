import { describe, expect, it } from "vitest";
import { ConfigError, readConfig } from "../src/env";
import { GITHUB_TOKEN, makeEnv, TOKEN, ZONE } from "./helpers";

describe("readConfig", () => {
  it("returns the validated settings", () => {
    expect(readConfig(makeEnv())).toEqual({
      token: TOKEN,
      zoneTag: ZONE,
      host: "tililix.cono.bi",
      repo: "Conobi/tililix",
      startDay: "2026-12-01",
      githubToken: null,
    });
  });

  it("passes an optional GitHub token through", () => {
    expect(readConfig(makeEnv({ GITHUB_TOKEN: GITHUB_TOKEN })).githubToken).toBe(GITHUB_TOKEN);
  });

  it.each([
    ["CF_ANALYTICS_TOKEN", undefined],
    ["CF_ANALYTICS_TOKEN", ""],
    ["CF_ANALYTICS_TOKEN", "short"],
    ["CF_ANALYTICS_TOKEN", `${TOKEN} extra`],
    ["CF_ANALYTICS_TOKEN", 42],
    ["ZONE_TAG", undefined],
    ["ZONE_TAG", "SET_ZONE_ID"],
    ["ZONE_TAG", ZONE.toUpperCase()],
    ["ZONE_TAG", `${ZONE}0`],
    ["HOST", undefined],
    ["HOST", ""],
    ["HOST", "tililix.cono.bi/evil"],
    ["HOST", "tililix.cono.bi:8080"],
    ["HOST", "localhost"],
    ["HOST", 'a"b.example'],
    ["REPO", undefined],
    ["REPO", "Conobi"],
    ["REPO", "Conobi/tililix/extra"],
    ["REPO", "../tililix"],
    ["REPO", "Conobi/tililix?x=1"],
    ["START_DAY", undefined],
    ["START_DAY", "SET_START_DAY"],
    ["START_DAY", "2026-02-30"],
    ["START_DAY", "2026-12-14T00:00:00Z"],
    ["GITHUB_TOKEN", ""],
    ["GITHUB_TOKEN", "short"],
    ["GITHUB_TOKEN", `${GITHUB_TOKEN} extra`],
    ["GITHUB_TOKEN", 42],
  ] as const)("refuses %s = %j", (key, value) => {
    expect(() => readConfig(makeEnv({ [key]: value }))).toThrow(ConfigError);
  });

  it("never puts a value in the error message", () => {
    try {
      readConfig(makeEnv({ HOST: "secret-looking/value" }));
      expect.unreachable();
    } catch (e) {
      expect(String(e)).toContain("HOST");
      expect(String(e)).not.toContain("secret-looking");
    }
  });
});
