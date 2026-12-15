/** Worker entry point: the public pages, and the six-hourly collection. */

import type { Env } from "./env";
import { handleRequest } from "./handler";
import { runScheduled } from "./scheduled";

export default {
  async fetch(request: Request, env: Env, _ctx: ExecutionContext): Promise<Response> {
    return handleRequest(request, env, new Date());
  },
  async scheduled(controller: ScheduledController, env: Env, _ctx: ExecutionContext): Promise<void> {
    await runScheduled(env, new Date(controller.scheduledTime));
  },
} satisfies ExportedHandler<Env>;
