/** Output formats: the HTML page, the Shields badge and the JSON figures. */

import type { Figures } from "./figures";

/** What the footer and the JSON report about the data's freshness. */
export interface Freshness {
  startDay: string;
  githubAt: string | null;
  repoThroughDay: string | null;
}

/** `1234567` as `1,234,567`, written by hand so the result never depends on a locale. */
export function formatCount(n: number): string {
  return String(Math.trunc(n)).replace(/\B(?=(\d{3})+(?!\d))/g, ",");
}

/** Escape text for an HTML text or double-quoted attribute position. */
export function escapeHtml(text: string): string {
  return text.replace(/[&<>"']/g, (c) => `&#${c.charCodeAt(0)};`);
}

const STYLE = "body{font:16px/1.5 system-ui,sans-serif;max-width:40rem;margin:2rem auto;padding:0 1rem}" +
  "table{border-collapse:collapse;width:100%}th,td{padding:.25rem .5rem;border-bottom:1px solid #8884;text-align:right}" +
  "th:first-child,td:first-child,th:nth-child(2),td:nth-child(2){text-align:left}footer{margin-top:2rem;font-size:.875rem;opacity:.8}";

/** The page: the 30-day total, one table per version (newest first), then the freshness footer. No scripts, no external resources. */
export function renderPage(figures: Figures, fresh: Freshness): string {
  const tables = figures.versions
    .map((v) => {
      const rows = v.lines
        .map((l) => `<tr><td>${escapeHtml(l.format)}</td><td>${escapeHtml(l.arch)}</td><td>${formatCount(l.total)}</td><td>${formatCount(l.last30)}</td></tr>`)
        .join("");
      return `<h2>${escapeHtml(v.version)}</h2><table><thead><tr><th>Format</th><th>Arch</th><th>Total</th><th>Last 30 days</th></tr></thead><tbody>${rows}</tbody></table>`;
    })
    .join("");
  const note = figures.estimated ? " Repository counts are estimates: some analytics rows were sampled." : "";
  const footer =
    `Repository counts since ${escapeHtml(fresh.startDay)}. ` +
    `GitHub counts updated ${escapeHtml(fresh.githubAt ?? "never")}; ` +
    `repository counts through ${escapeHtml(fresh.repoThroughDay ?? "no day yet")}.${note}`;
  return (
    `<!doctype html><html lang="en"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1">` +
    `<title>Tililix downloads</title><style>${STYLE}</style></head><body>` +
    `<h1>Tililix downloads</h1><p><strong>${formatCount(figures.last30)}</strong> downloads in the last 30 days.</p>` +
    `${tables}<footer>${footer}</footer></body></html>`
  );
}

/**
 * Tabler's `download` icon (MIT), stroked in the tint of the release badge's logo: Shields cannot recolour a
 * custom SVG, so the colour is baked in.
 */
const DOWNLOAD_ICON =
  '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#F0F9FF" stroke-width="2" ' +
  'stroke-linecap="round" stroke-linejoin="round"><path d="M4 17v2a2 2 0 0 0 2 2h12a2 2 0 0 0 2 -2v-2"/>' +
  '<path d="M7 11l5 5l5 -5"/><path d="M12 4l0 12"/></svg>';

/**
 * Shields endpoint JSON counting every version over the last 30 days, styled like the README's other badges:
 * the download icon stands in for the word, so the label is only "/month".
 */
export function renderBadge(figures: Figures): string {
  return JSON.stringify({
    schemaVersion: 1,
    label: "/month",
    message: formatCount(figures.last30),
    style: "flat-square",
    labelColor: "282E37",
    color: "b4e1fd",
    logoSvg: DOWNLOAD_ICON,
  });
}

/** The page's figures for scripts. */
export function renderJson(figures: Figures, fresh: Freshness): string {
  return JSON.stringify({
    last30: figures.last30,
    estimated: figures.estimated,
    repositoryCountsSince: fresh.startDay,
    githubUpdatedAt: fresh.githubAt,
    repositoryCountsThrough: fresh.repoThroughDay,
    versions: figures.versions,
  });
}
