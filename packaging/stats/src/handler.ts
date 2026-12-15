/** The public HTTP surface: `/stats`, `/stats/badge.json` and `/stats.json`. */

import { utcDay } from "./days";
import { readConfig, type RawEnv } from "./env";
import { computeFigures } from "./figures";
import { renderBadge, renderJson, renderPage } from "./render";
import { readStoredData } from "./store";

const HTML = "text/html; charset=utf-8";
const JSON_TYPE = "application/json; charset=utf-8";
const CSP = "default-src 'none'; style-src 'unsafe-inline'";

/** A response with the headers every answer carries; HEAD gets the headers and no body. */
function respond(request: Request, status: number, body: string | null, headers: Record<string, string>): Response {
  const all = { "Cache-Control": "public, max-age=3600", "X-Content-Type-Options": "nosniff", ...headers };
  return new Response(request.method === "HEAD" ? null : body, { status, headers: all });
}

/** A failure the owner must see: no body, and never cached, so a fix shows at once. */
function failure(): Response {
  return new Response(null, { status: 500, headers: { "Cache-Control": "no-store", "X-Content-Type-Options": "nosniff" } });
}

/**
 * Answer one request at `now`. GET and HEAD only (HEAD gets GET's headers and no body); any other
 * `/stats*` path is a 404. A bad var or secret, or a database error, is a bodiless 500.
 */
export async function handleRequest(request: Request, env: RawEnv & { DB: D1Database }, now: Date): Promise<Response> {
  let config;
  try {
    config = readConfig(env);
  } catch {
    return failure();
  }
  if (request.method !== "GET" && request.method !== "HEAD") return respond(request, 405, null, { Allow: "GET, HEAD" });
  const path = new URL(request.url).pathname;
  if (path !== "/stats" && path !== "/stats/badge.json" && path !== "/stats.json") return respond(request, 404, null, {});

  try {
    const data = await readStoredData(env.DB, config.startDay);
    const figures = computeFigures(data.snapshots, data.repo, config.startDay, utcDay(now));
    const fresh = { startDay: config.startDay, githubAt: data.githubAt, repoThroughDay: data.repoThroughDay };
    if (path === "/stats") return respond(request, 200, renderPage(figures, fresh), { "Content-Type": HTML, "Content-Security-Policy": CSP });
    if (path === "/stats/badge.json") return respond(request, 200, renderBadge(figures), { "Content-Type": JSON_TYPE });
    return respond(request, 200, renderJson(figures, fresh), { "Content-Type": JSON_TYPE });
  } catch (error) {
    console.error(error instanceof Error ? error.message : "request failed");
    return failure();
  }
}
