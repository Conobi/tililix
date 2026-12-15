/** Repository step: per-day package download rows from Cloudflare's GraphQL analytics. */

import { addDays, utcDay } from "./days";
import type { Config } from "./env";
import { getMeta, META_REPO_THROUGH_DAY, type RepoDayRow, replaceRepoDay } from "./store";

const ENDPOINT = "https://api.cloudflare.com/client/v4/graphql";
/** The query's `limit`: a result this long may be truncated and is refused. */
export const ROW_LIMIT = 10_000;
/** How many complete days back a run re-fetches. */
export const LOOKBACK_DAYS = 7;

const QUERY = `query ($zone: String!, $since: Time!, $until: Time!, $host: String!) {
  viewer { zones(filter: { zoneTag: $zone }) {
    httpRequestsAdaptiveGroups(limit: ${ROW_LIMIT}, filter: {
      datetime_geq: $since, datetime_lt: $until,
      clientRequestHTTPHost: $host, requestSource: "eyeball",
      clientRequestHTTPMethodName: "GET", edgeResponseStatus: 200,
      OR: [{ clientRequestPath_like: "/deb/pool/%" }, { clientRequestPath_like: "/rpm/%.rpm" }]
    }) {
      count
      avg { sampleInterval }
      dimensions { clientRequestPath userAgent edgeResponseStatus }
    }
  } }
}`;

/** Narrow to a JSON object: not null, not an array. */
function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

/** Validate one analytics group and rename it to a stored row; any unexpected shape fails. */
function parseGroup(group: unknown): RepoDayRow {
  const avg = isRecord(group) ? group.avg : undefined;
  const dims = isRecord(group) ? group.dimensions : undefined;
  if (
    !isRecord(group) || !isRecord(avg) || !isRecord(dims) ||
    !Number.isInteger(group.count) || (group.count as number) < 0 ||
    typeof avg.sampleInterval !== "number" || !(avg.sampleInterval >= 1) || !Number.isFinite(avg.sampleInterval) ||
    typeof dims.clientRequestPath !== "string" || typeof dims.userAgent !== "string" || !Number.isInteger(dims.edgeResponseStatus)
  ) {
    throw new Error("analytics: malformed row");
  }
  return {
    path: dims.clientRequestPath,
    userAgent: dims.userAgent,
    status: dims.edgeResponseStatus as number,
    requests: group.count as number,
    sampleInterval: avg.sampleInterval,
  };
}

/**
 * The package-file rows of one complete UTC day. Throws on a non-2xx answer, on any GraphQL error
 * (even in an HTTP 200), on a missing zone, and on a result of exactly `ROW_LIMIT` rows.
 */
export async function fetchRepoDay(config: Config, day: string): Promise<RepoDayRow[]> {
  const response = await fetch(ENDPOINT, {
    method: "POST",
    headers: { Authorization: `Bearer ${config.token}`, "Content-Type": "application/json" },
    body: JSON.stringify({
      query: QUERY,
      variables: { zone: config.zoneTag, host: config.host, since: `${day}T00:00:00Z`, until: `${addDays(day, 1)}T00:00:00Z` },
    }),
  });
  if (!response.ok) throw new Error(`analytics: HTTP ${response.status}`);
  let body: unknown;
  try {
    body = await response.json();
  } catch {
    throw new Error("analytics: response is not JSON");
  }
  if (!isRecord(body)) throw new Error("analytics: unexpected response");
  if (Array.isArray(body.errors) && body.errors.length > 0) {
    const first: unknown = body.errors[0];
    const message = isRecord(first) && typeof first.message === "string" ? `: ${first.message.slice(0, 200)}` : "";
    throw new Error(`analytics: GraphQL errors${message}`);
  }
  const viewer = isRecord(body.data) ? body.data.viewer : undefined;
  const zones = isRecord(viewer) ? viewer.zones : undefined;
  const zone = Array.isArray(zones) && zones.length === 1 ? zones[0] : undefined;
  const groups = isRecord(zone) ? zone.httpRequestsAdaptiveGroups : undefined;
  if (!Array.isArray(groups)) throw new Error("analytics: zone missing from the response");
  if (groups.length >= ROW_LIMIT) throw new Error("analytics: result may be truncated");
  return groups.map(parseGroup);
}

/**
 * Fetch and store each complete day in `[max(START_DAY, today-7), today-1]`, one atomic write per day.
 * `repo_through_day` advances only over days that follow it directly. A day that fails is skipped and
 * the others still run; the step then throws once, naming the days that failed.
 */
export async function collectRepo(db: D1Database, config: Config, now: Date): Promise<void> {
  const today = utcDay(now);
  const first = [config.startDay, addDays(today, -LOOKBACK_DAYS)].reduce((a, b) => (a > b ? a : b));
  const last = addDays(today, -1);
  let through = (await getMeta(db, META_REPO_THROUGH_DAY)) ?? addDays(config.startDay, -1);
  const failures: string[] = [];
  for (let day = first; day <= last; day = addDays(day, 1)) {
    try {
      const rows = await fetchRepoDay(config, day);
      const advanced = through === addDays(day, -1);
      await replaceRepoDay(db, day, rows, advanced ? day : null);
      if (advanced) through = day;
    } catch (error) {
      failures.push(`${day}: ${error instanceof Error ? error.message : "unknown error"}`);
    }
  }
  if (failures.length > 0) throw new Error(`repository counts failed for ${failures.join("; ")}`);
}
