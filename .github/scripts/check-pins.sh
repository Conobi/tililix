#!/usr/bin/env bash
# Fails when a workflow or action uses a third-party action that is not pinned
# to a full commit SHA. Local actions (./...) are exempt.
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
bad="$(grep -rnE '^[[:space:]]*(-[[:space:]]+)?uses:[[:space:]]*[^./[:space:]]' \
  "$root/.github/workflows" "$root/.github/actions" |
  grep -vE 'uses:[[:space:]]*[^@[:space:]]+@[0-9a-f]{40}([[:space:]]|$)' || true)"
if [ -n "$bad" ]; then
  printf 'Actions not pinned to a commit SHA:\n%s\n' "$bad" >&2
  exit 1
fi
echo "all third-party actions are pinned"
