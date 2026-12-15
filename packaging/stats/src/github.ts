/** GitHub step: snapshot every release asset's cumulative download count. */

import { utcDay } from "./days";
import type { Config } from "./env";
import { type AssetCount, writeGithubSnapshot } from "./store";

const MAX_PAGES = 10;
const NEXT_LINK = /<([^>]+)>\s*;\s*rel="next"/;

/** Narrow to a JSON object: not null, not an array. */
function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

/** Validate a releases page strictly and flatten it; any malformed release or asset fails the whole page. */
function parseReleases(body: unknown): AssetCount[] {
  if (!Array.isArray(body)) throw new Error("GitHub releases: expected an array");
  const counts: AssetCount[] = [];
  for (const release of body) {
    if (!isRecord(release) || typeof release.tag_name !== "string" || !Array.isArray(release.assets)) {
      throw new Error("GitHub releases: malformed release");
    }
    for (const asset of release.assets) {
      if (!isRecord(asset) || typeof asset.name !== "string" || !Number.isInteger(asset.download_count) || (asset.download_count as number) < 0) {
        throw new Error("GitHub releases: malformed asset");
      }
      counts.push({ tag: release.tag_name, asset: asset.name, downloads: asset.download_count as number });
    }
  }
  return counts;
}

/**
 * Why GitHub refused a request, for the run's log: status, remaining quota when GitHub sent it, and the start
 * of its JSON `message`. Never includes request headers, so the token cannot leak into it.
 */
async function refusal(response: Response): Promise<string> {
  const remaining = response.headers.get("x-ratelimit-remaining");
  let message = "";
  try {
    const body: unknown = await response.json();
    if (isRecord(body) && typeof body.message === "string") message = `: ${body.message.slice(0, 200)}`;
  } catch {
    // No JSON body: the status says enough.
  }
  return `GitHub releases: HTTP ${response.status}${remaining === null ? "" : ` (rate limit remaining ${remaining})`}${message}`;
}

/**
 * Every asset of the repository's releases, following `Link: rel="next"` for at most ten pages; a still-pending eleventh page throws rather than yielding a partial list.
 * A next link that leaves the releases endpoint of `repo` is refused rather than followed. `token`, when set,
 * is sent as a Bearer token (5,000 requests an hour instead of the shared anonymous 60).
 */
export async function fetchAssetCounts(repo: string, token: string | null): Promise<AssetCount[]> {
  const headers: Record<string, string> = { "User-Agent": "tililix-stats", Accept: "application/vnd.github+json" };
  if (token !== null) headers.Authorization = `Bearer ${token}`;
  const first = `https://api.github.com/repos/${repo}/releases?per_page=100`;
  const allowed = `https://api.github.com/repos/${repo}/releases?`.toLowerCase();
  const counts: AssetCount[] = [];
  let url: string | null = first;
  for (let page = 0; url !== null && page < MAX_PAGES; page++) {
    const response: Response = await fetch(url, { headers });
    if (!response.ok) throw new Error(await refusal(response));
    let body: unknown;
    try {
      body = await response.json();
    } catch {
      throw new Error("GitHub releases: response is not JSON");
    }
    counts.push(...parseReleases(body));
    const next: string | undefined = NEXT_LINK.exec(response.headers.get("Link") ?? "")?.[1];
    if (next !== undefined && !next.toLowerCase().startsWith(allowed)) throw new Error("GitHub releases: next link leaves the endpoint");
    url = next ?? null;
  }
  if (url !== null) throw new Error(`GitHub releases: more than ${MAX_PAGES} pages`);
  return counts;
}

/** Fetch the counts, then write today's snapshot; a failure writes nothing. */
export async function collectGithub(db: D1Database, config: Config, now: Date): Promise<void> {
  const counts = await fetchAssetCounts(config.repo, config.githubToken);
  await writeGithubSnapshot(db, utcDay(now), counts, now.toISOString());
}
