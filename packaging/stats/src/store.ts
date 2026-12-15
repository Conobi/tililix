/** Every SQL statement of the Worker. Each write function is one atomic `DB.batch`. */

import type { RepoRow, SnapshotRow } from "./figures";

export const META_GITHUB_AT = "github_at";
export const META_REPO_THROUGH_DAY = "repo_through_day";

// D1 allows 100 bound parameters per statement; stay under it with whole rows.
const GITHUB_ROWS_PER_STATEMENT = 20; // 4 parameters each
const REPO_ROWS_PER_STATEMENT = 15; // 6 parameters each

/** One release asset and its cumulative GitHub download count. */
export interface AssetCount {
  tag: string;
  asset: string;
  downloads: number;
}

/** One analytics row of a single day, as received. */
export type RepoDayRow = Omit<RepoRow, "day">;

/** Split into consecutive parts of at most `size` items. */
function chunks<T>(items: readonly T[], size: number): T[][] {
  const out: T[][] = [];
  for (let i = 0; i < items.length; i += size) out.push(items.slice(i, i + size));
  return out;
}

/** `(?, ?), (?, ?)` for `rows` rows of `columns` parameters. */
function placeholders(rows: number, columns: number): string {
  const group = `(${Array<string>(columns).fill("?").join(", ")})`;
  return Array<string>(rows).fill(group).join(", ");
}

/** Upsert statement for one `meta` key, to join a batch. */
function setMeta(db: D1Database, key: string, value: string): D1PreparedStatement {
  return db.prepare("INSERT INTO meta (key, value) VALUES (?, ?) ON CONFLICT(key) DO UPDATE SET value = excluded.value").bind(key, value);
}

/** Upsert today's cumulative counts and stamp `github_at`, atomically. A same-day rerun overwrites. */
export async function writeGithubSnapshot(db: D1Database, day: string, counts: readonly AssetCount[], runTime: string): Promise<void> {
  const statements = chunks(counts, GITHUB_ROWS_PER_STATEMENT).map((part) =>
    db
      .prepare(
        `INSERT INTO github_snapshot (day, tag, asset, downloads) VALUES ${placeholders(part.length, 4)} ` +
          "ON CONFLICT(day, asset) DO UPDATE SET tag = excluded.tag, downloads = excluded.downloads",
      )
      .bind(...part.flatMap((c) => [day, c.tag, c.asset, c.downloads])),
  );
  statements.push(setMeta(db, META_GITHUB_AT, runTime));
  await db.batch(statements);
}

/** Replace one day's repository rows (delete then insert) and, when given, move `repo_through_day`, atomically. */
export async function replaceRepoDay(db: D1Database, day: string, rows: readonly RepoDayRow[], throughDay: string | null): Promise<void> {
  const statements = [db.prepare("DELETE FROM repo_daily WHERE day = ?").bind(day)];
  for (const part of chunks(rows, REPO_ROWS_PER_STATEMENT)) {
    statements.push(
      db
        .prepare(`INSERT INTO repo_daily (day, path, user_agent, status, requests, sample_interval) VALUES ${placeholders(part.length, 6)}`)
        .bind(...part.flatMap((r) => [day, r.path, r.userAgent, r.status, r.requests, r.sampleInterval])),
    );
  }
  if (throughDay !== null) statements.push(setMeta(db, META_REPO_THROUGH_DAY, throughDay));
  await db.batch(statements);
}

/** The stored value of a `meta` key, or null when never set. */
export async function getMeta(db: D1Database, key: string): Promise<string | null> {
  const row = await db.prepare("SELECT value FROM meta WHERE key = ?").bind(key).first<{ value: string }>();
  return row?.value ?? null;
}

/** Everything the figures and the footer need, read in one batch. */
export interface StoredData {
  snapshots: SnapshotRow[];
  repo: RepoRow[];
  githubAt: string | null;
  repoThroughDay: string | null;
}

/** Read the stored observations; only status-200 repository rows from `startDay` on can ever count. */
export async function readStoredData(db: D1Database, startDay: string): Promise<StoredData> {
  const [snapshots, repo, meta] = await db.batch<Record<string, unknown>>([
    db.prepare("SELECT day, asset, downloads FROM github_snapshot"),
    db
      .prepare("SELECT day, path, user_agent AS userAgent, status, requests, sample_interval AS sampleInterval FROM repo_daily WHERE day >= ? AND status = 200")
      .bind(startDay),
    db.prepare("SELECT key, value FROM meta"),
  ]);
  const metaMap = new Map((meta!.results as { key: string; value: string }[]).map((r) => [r.key, r.value]));
  return {
    snapshots: snapshots!.results as unknown as SnapshotRow[],
    repo: repo!.results as unknown as RepoRow[],
    githubAt: metaMap.get(META_GITHUB_AT) ?? null,
    repoThroughDay: metaMap.get(META_REPO_THROUGH_DAY) ?? null,
  };
}
