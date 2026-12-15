/** Pure aggregation of stored observations into the published figures. */

import { type Arch, compareVersions, type Format, parseAsset, repoDownload } from "./classify";
import { addDays } from "./days";

/** Length of the "last 30 days" window, in UTC days. */
export const WINDOW_DAYS = 30;

/** One stored GitHub observation: the cumulative count of one asset on one day. */
export interface SnapshotRow {
  day: string;
  asset: string;
  downloads: number;
}

/** One stored analytics row of one complete UTC day. */
export interface RepoRow {
  day: string;
  path: string;
  userAgent: string;
  status: number;
  requests: number;
  sampleInterval: number;
}

/** Totals of one version, format and arch. */
export interface FigureLine {
  format: Format;
  arch: Arch;
  total: number;
  last30: number;
}

/** All lines of one version, with their sums. */
export interface VersionFigures {
  version: string;
  total: number;
  last30: number;
  lines: FigureLine[];
}

/** The published numbers: the page, the badge and the JSON all render this. */
export interface Figures {
  last30: number;
  /** True when a counted repository row was sampled, so repository counts are estimates. */
  estimated: boolean;
  /** Newest version first. */
  versions: VersionFigures[];
}

const FORMATS: readonly Format[] = ["deb", "rpm", "tarball", "flatpak"];
const ARCHES: readonly Arch[] = ["x86_64", "aarch64"];

interface Tally {
  version: string;
  format: Format;
  arch: Arch;
  total: number;
  last30: number;
}

/** The running tally for one version, format and arch, created on first use. */
function tallyFor(tallies: Map<string, Tally>, version: string, format: Format, arch: Arch): Tally {
  const key = `${version}|${format}|${arch}`;
  let tally = tallies.get(key);
  if (tally === undefined) {
    tally = { version, format, arch, total: 0, last30: 0 };
    tallies.set(key, tally);
  }
  return tally;
}

/**
 * Totals and last-30-days figures per version, format and arch.
 *
 * GitHub counts are cumulative: the total is an asset's newest snapshot, and the window figure is its
 * growth since the newest snapshot on or before the window start (see the base rules below). Repository
 * counts are per complete day, so they are summed; `startDay` bounds the total, `today` is not complete.
 */
export function computeFigures(snapshots: readonly SnapshotRow[], repo: readonly RepoRow[], startDay: string, today: string): Figures {
  const windowStart = addDays(today, -WINDOW_DAYS);
  const yesterday = addDays(today, -1);
  const tallies = new Map<string, Tally>();
  let estimated = false;

  const byAsset = new Map<string, SnapshotRow[]>();
  let globalFirst: string | null = null;
  for (const row of snapshots) {
    if (globalFirst === null || row.day < globalFirst) globalFirst = row.day;
    const rows = byAsset.get(row.asset);
    if (rows === undefined) byAsset.set(row.asset, [row]);
    else rows.push(row);
  }
  for (const [asset, rows] of byAsset) {
    const identity = parseAsset(asset);
    if (identity === null) continue;
    rows.sort((a, b) => (a.day < b.day ? -1 : a.day > b.day ? 1 : 0));
    const first = rows[0]!;
    const latest = rows[rows.length - 1]!;
    const atOrBeforeWindow = rows.filter((r) => r.day <= windowStart).pop();
    // Newer than the whole history and the window: released inside it, so every download is new.
    const base = atOrBeforeWindow?.downloads ?? (first.day > globalFirst! ? 0 : first.downloads);
    const tally = tallyFor(tallies, identity.version, identity.format, identity.arch);
    tally.total += latest.downloads;
    tally.last30 += Math.max(0, latest.downloads - base);
  }

  for (const row of repo) {
    if (row.day < startDay) continue;
    const identity = repoDownload(row);
    if (identity === null) continue;
    if (row.sampleInterval > 1) estimated = true;
    const tally = tallyFor(tallies, identity.version, identity.format, identity.arch);
    tally.total += row.requests;
    if (row.day >= windowStart && row.day <= yesterday) tally.last30 += row.requests;
  }

  const byVersion = new Map<string, VersionFigures>();
  for (const t of tallies.values()) {
    let version = byVersion.get(t.version);
    if (version === undefined) {
      version = { version: t.version, total: 0, last30: 0, lines: [] };
      byVersion.set(t.version, version);
    }
    version.total += t.total;
    version.last30 += t.last30;
    version.lines.push({ format: t.format, arch: t.arch, total: t.total, last30: t.last30 });
  }
  const versions = [...byVersion.values()].sort((a, b) => compareVersions(b.version, a.version));
  for (const v of versions) {
    v.lines.sort((a, b) => FORMATS.indexOf(a.format) - FORMATS.indexOf(b.format) || ARCHES.indexOf(a.arch) - ARCHES.indexOf(b.arch));
  }
  return { last30: versions.reduce((sum, v) => sum + v.last30, 0), estimated, versions };
}
