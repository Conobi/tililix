#!/usr/bin/env bash
# Owner-run setup and deploy of the tililix-stats Worker. Release CI never runs it: the Worker holds a
# read-only analytics token and a D1 database, and code updates are rare. Run the steps in this order,
# once, with the browser login (`wrangler login`, then `wrangler logout`) or a TEMPORARY admin token.
#
#   1. Create the token in the Cloudflare dashboard: Zone > Analytics > Read on cono.bi, no expiry.
#   2. npm ci --prefix packaging/stats && packaging/stats/node_modules/.bin/wrangler login
#   3. deploy.sh create-db   prints the new database_id: put it in wrangler.jsonc ("SET_DATABASE_ID").
#   4. In wrangler.jsonc replace "SET_ZONE_ID" with the cono.bi zone id, and "SET_START_DAY" with today's
#      UTC date (YYYY-MM-DD). START_DAY is the first counted day: set it once and never change it. Commit.
#   5. deploy.sh check       fails closed while any placeholder or malformed value is left.
#   6. deploy.sh migrate     applies migrations/ to the remote database.
#   7. deploy.sh secret      prompts for the token (never on a command line); if wrangler offers to create
#                            the Worker, answer yes.
#   8. Create a GitHub fine-grained token (Settings > Developer settings > Fine-grained tokens): public
#      repositories, read-only, no permissions, no expiration. Then `deploy.sh github-secret` (prompts for it).
#      Without it GitHub's shared anonymous limit refuses most runs from Cloudflare's egress IPs.
#   9. deploy.sh deploy      runs `check`, then deploys the Worker with its route and cron trigger.
#  10. Record the route tililix.cono.bi/stats* wherever the zone's routes are tracked (no DNS change), then
#      `wrangler logout`.
#
# Code updates: only `deploy.sh deploy`. Afterwards check /stats/badge.json, /stats, and the CPU time of the
# first scheduled run in the Workers dashboard.
#
#   deploy.sh create-db | check [CONFIG] | migrate | secret | github-secret | deploy
set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
wrangler="$here/node_modules/.bin/wrangler"

# Print the string value of KEY in the wrangler config FILE ("" when absent). Values hold no quotes.
value_of() {
  sed -n "s/.*\"$2\"[[:space:]]*:[[:space:]]*\"\\([^\"]*\\)\".*/\\1/p" "$1" | head -n 1
}

# Fail unless every value the Worker cannot run without is filled in and well formed.
check_config() {
  local file="$1" bad=0 zone start dbid
  [ -f "$file" ] || { echo "deploy.sh: no config at $file" >&2; return 1; }
  zone="$(value_of "$file" ZONE_TAG)"
  start="$(value_of "$file" START_DAY)"
  dbid="$(value_of "$file" database_id)"
  [[ "$zone" =~ ^[0-9a-f]{32}$ ]] || { echo "deploy.sh: ZONE_TAG must be the 32-hex zone id of cono.bi" >&2; bad=1; }
  [[ "$dbid" =~ ^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$ ]] || { echo "deploy.sh: database_id must be the UUID printed by create-db" >&2; bad=1; }
  if [[ "$start" =~ ^[0-9]{4}-[0-9]{2}-[0-9]{2}$ ]] && [ "$(date -u -d "$start" +%F 2> /dev/null || true)" = "$start" ]; then
    :
  else
    echo "deploy.sh: START_DAY must be a real YYYY-MM-DD date" >&2
    bad=1
  fi
  return "$bad"
}

# wrangler is pinned in package.json and installed from the committed lockfile.
wr() {
  [ -x "$wrangler" ] || npm ci --prefix "$here"
  "$wrangler" --cwd "$here" "$@"
}

case "${1:-}" in
  create-db) wr d1 create tililix-stats ;;
  check) check_config "${2:-$here/wrangler.jsonc}" ;;
  migrate) wr d1 migrations apply tililix-stats --remote ;;
  secret) wr secret put CF_ANALYTICS_TOKEN ;;
  github-secret) wr secret put GITHUB_TOKEN ;;
  deploy)
    check_config "$here/wrangler.jsonc"
    wr deploy
    ;;
  *)
    echo "usage: deploy.sh create-db | check [CONFIG] | migrate | secret | github-secret | deploy" >&2
    exit 2
    ;;
esac
