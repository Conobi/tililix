/** Worker bindings, and the validation that turns them into a trusted `Config`. */

import { isDay } from "./days";

/**
 * Bindings declared in wrangler.jsonc plus the `CF_ANALYTICS_TOKEN` secret and the optional `GITHUB_TOKEN`
 * secret: Workers share egress IPs, so GitHub's anonymous 60-requests-an-hour limit is usually spent before
 * our call and a read-only token is what makes the snapshot work on Cloudflare.
 */
export interface Env {
  DB: D1Database;
  CF_ANALYTICS_TOKEN: string;
  GITHUB_TOKEN?: string;
  ZONE_TAG: string;
  HOST: string;
  REPO: string;
  START_DAY: string;
}

/** Validated settings; nothing in it comes from a default (an absent GitHub token is `null`, not a guess). */
export interface Config {
  token: string;
  zoneTag: string;
  host: string;
  repo: string;
  startDay: string;
  githubToken: string | null;
}

/** Raised when a var or secret is missing or malformed; the message names the key, never its value. */
export class ConfigError extends Error {}

const ZONE_TAG = /^[0-9a-f]{32}$/;
const HOST = /^(?=.{1,253}$)[a-z0-9]([a-z0-9-]*[a-z0-9])?(\.[a-z0-9]([a-z0-9-]*[a-z0-9])?)+$/;
const REPO = /^[A-Za-z0-9][A-Za-z0-9-]*\/(?!\.{1,2}$)[A-Za-z0-9_.-]+$/;
const TOKEN = /^[A-Za-z0-9_-]{20,200}$/;

/** An environment whose values are not yet trusted. */
export type RawEnv = Partial<Record<keyof Env, unknown>>;

/** The string at `key`, or a `ConfigError` naming only the key when it is absent or `ok` refuses it. */
function need(env: RawEnv, key: keyof Env, ok: (v: string) => boolean): string {
  const value = env[key];
  if (typeof value !== "string" || !ok(value)) throw new ConfigError(`missing or malformed ${key}`);
  return value;
}

/** Validate every var and secret, throwing `ConfigError` on the first bad one. */
export function readConfig(env: RawEnv): Config {
  return {
    token: need(env, "CF_ANALYTICS_TOKEN", (v) => TOKEN.test(v)),
    zoneTag: need(env, "ZONE_TAG", (v) => ZONE_TAG.test(v)),
    host: need(env, "HOST", (v) => HOST.test(v)),
    repo: need(env, "REPO", (v) => REPO.test(v)),
    startDay: need(env, "START_DAY", isDay),
    githubToken: env.GITHUB_TOKEN === undefined ? null : need(env, "GITHUB_TOKEN", (v) => TOKEN.test(v)),
  };
}
