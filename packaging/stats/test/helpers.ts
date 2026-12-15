import { env } from "cloudflare:workers";
import type { Env } from "../src/env";

export const TOKEN = "test_token_0123456789abcdef0123456789";
export const GITHUB_TOKEN = "github_pat_test0123456789abcdefABCDEF";
export const ZONE = "0123456789abcdef0123456789abcdef";

/** A complete, valid Env on the local D1; `overrides` replace or (with undefined) drop one key. */
export function makeEnv(overrides: Partial<Record<keyof Env, unknown>> = {}): Env {
  const base: Record<string, unknown> = {
    DB: env.DB,
    CF_ANALYTICS_TOKEN: TOKEN,
    ZONE_TAG: ZONE,
    HOST: "tililix.cono.bi",
    REPO: "Conobi/tililix",
    START_DAY: "2026-12-01",
  };
  for (const [key, value] of Object.entries(overrides)) {
    if (value === undefined) delete base[key];
    else base[key] = value;
  }
  return base as unknown as Env;
}

/** Empty all three tables. */
export async function resetDb(): Promise<void> {
  await env.DB.batch([
    env.DB.prepare("DELETE FROM github_snapshot"),
    env.DB.prepare("DELETE FROM repo_daily"),
    env.DB.prepare("DELETE FROM meta"),
  ]);
}
