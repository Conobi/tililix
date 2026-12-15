/** The cron run: two independent steps, one failing never skips the other. */

import { readConfig, type RawEnv } from "./env";
import { collectGithub } from "./github";
import { collectRepo } from "./graphql";

/**
 * Run the GitHub snapshot and the repository counts at `now`.
 * Throws after both ran if either failed, so the Workers dashboard shows the failed run and the next
 * run (six hours later) redoes the work. A bad var or secret throws before anything runs.
 */
export async function runScheduled(env: RawEnv & { DB: D1Database }, now: Date): Promise<void> {
  const config = readConfig(env);
  const failures: unknown[] = [];
  for (const step of [collectGithub, collectRepo]) {
    try {
      await step(env.DB, config, now);
    } catch (error) {
      console.error(error instanceof Error ? error.message : "step failed");
      failures.push(error);
    }
  }
  if (failures.length > 0) throw new AggregateError(failures, `${failures.length} of 2 collection steps failed`);
}
