#!/usr/bin/env bash
# One-time creation of the Worker and its route, run by the owner with the browser login (`wrangler login`,
# then `wrangler logout`) or a TEMPORARY admin token (Workers Admin plus Zone > Workers Routes: Edit on
# cono.bi), deleted afterwards. The CI token cannot do this: it has no zone permission, and `wrangler deploy`
# with `routes` touches the zone on every run.
#
# Deploys a placeholder with none of the repository indexes, so the first real publish still sees a clean
# 404 for InRelease and both repomd.xml files. Fails closed: it refuses unless the site answers a clean 404
# (or does not resolve yet) for the indexes and the key, and the Worker has no deployment.
#
#   CLOUDFLARE_ACCOUNT_ID=... [CLOUDFLARE_API_TOKEN=...] create-worker.sh
#   create-worker.sh --check DIR       only check that DIR holds none of the indexes (no network)
set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
site=https://tililix.cono.bi

# Fail if DIR would serve any index a client or the builder takes for a live repository.
check_placeholder() {
  local dir="$1" found
  found="$(find "$dir" -type f \( -name InRelease -o -name Release -o -name Release.gpg -o -name 'Packages*' \
    -o -name repomd.xml -o -name 'repomd.xml.asc' -o -name '*.deb' -o -name '*.rpm' -o -name gpg.key \) -print)"
  if [ -n "$found" ]; then
    echo "create-worker.sh: the placeholder must hold no repository files, found:" >&2
    echo "$found" >&2
    return 1
  fi
}

# One HTTP probe, reduced to a word: the status code, `nxdomain` (the name does not resolve: curl exit 6)
# or `error` (any other failure: timeout, TLS, reset...).
probe() {
  local code rc=0
  code="$(curl -s -o /dev/null -w '%{http_code}' --max-time 20 "$1")" || rc=$?
  case "$rc" in
    0) echo "$code" ;;
    6) echo nxdomain ;;
    *) echo error ;;
  esac
}

# Succeed only if every probe outcome says "no repository is served here": a clean 404, a name that does not
# resolve (the DNS record is not created yet), or Cloudflare's own "no origin" answer for a proxied record that
# no route serves yet (521-523; the Worker existence check below is what protects a live site from those).
# Anything else (200, 5xx, timeouts) may be a live repository in an outage: refuse.
decide_probes() {
  local outcome
  for outcome in "$@"; do
    case "$outcome" in
      404 | nxdomain | 521 | 522 | 523) ;;
      *) echo "create-worker.sh: a probe of the site answered '$outcome': it may be live, refusing" >&2; return 1 ;;
    esac
  done
}

# Succeed only if `wrangler deployments status --json` (exit status $1, output $2) proved the Worker absent:
# a failure carrying Cloudflare's not-found code 10007. Success means a deployment exists; any other failure
# (bad token, outage) proves nothing.
decide_worker() {
  if [ "$1" -eq 0 ]; then
    echo "create-worker.sh: the Worker already has a deployment; use the normal publish, or wrangler rollback" >&2
    return 1
  fi
  case "$2" in
    *"code: 10007"*) ;;
    *) echo "create-worker.sh: cannot tell whether the Worker exists, refusing" >&2; return 1 ;;
  esac
}

case "${1:-}" in
  --check)
    [ "$#" -eq 2 ] || { echo "usage: create-worker.sh --check DIR" >&2; exit 2; }
    check_placeholder "$2"
    exit 0
    ;;
  --decide-probes)
    shift
    decide_probes "$@"
    exit $?
    ;;
  --decide-worker)
    [ "$#" -eq 3 ] || { echo "usage: create-worker.sh --decide-worker STATUS OUTPUT" >&2; exit 2; }
    decide_worker "$2" "$3"
    exit $?
    ;;
esac
[ "$#" -eq 0 ] || { echo "usage: create-worker.sh [--check DIR]" >&2; exit 2; }
: "${CLOUDFLARE_ACCOUNT_ID:?set the account id}"

# A site that already answers must not be replaced by a placeholder.
outcomes=()
for path in deb/dists/stable/InRelease gpg.key rpm/x86_64/repodata/repomd.xml rpm/aarch64/repodata/repomd.xml; do
  outcomes+=("$(probe "$site/$path")")
done
decide_probes "${outcomes[@]}"

cd "$here"
npm ci --ignore-scripts
# Without a token, wrangler uses the browser login. `whoami` exits 0 even when logged out, so the login
# counts only if it lists this account; refuse before touching anything rather than open a login page mid-run.
# (Captured first: `| grep -q` under pipefail would fail on wrangler's SIGPIPE even when the account is there.)
if [ -z "${CLOUDFLARE_API_TOKEN:-}" ] &&
  ! [[ "$(WRANGLER_SEND_METRICS=false npx --no-install wrangler whoami 2>&1 || true)" == *"$CLOUDFLARE_ACCOUNT_ID"* ]]; then
  echo "create-worker.sh: set CLOUDFLARE_API_TOKEN, or run 'npx wrangler login' with access to this account" >&2
  exit 1
fi
rc=0
status="$(WRANGLER_SEND_METRICS=false npx --no-install wrangler deployments status --json 2>&1)" || rc=$?
decide_worker "$rc" "$status"

dir="$(mktemp -d)"
trap 'rm -rf "$dir"' EXIT
printf 'Tililix package repositories: nothing published yet.\n' > "$dir/placeholder.txt"
check_placeholder "$dir"

WRANGLER_SEND_METRICS=false npx --no-install wrangler deploy --assets "$dir" --message "placeholder"
