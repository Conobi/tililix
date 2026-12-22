#!/usr/bin/env bash
# Prints true unless every change since BASE is an edit to an existing po/<language>.po.
# A translation-only pull request then skips the build jobs; anything unusual counts as code.
# usage: changed-code.sh BASE_SHA
set -euo pipefail

base="${1:-}"
if ! git cat-file -e "${base:-none}^{commit}" 2>/dev/null; then
  echo true
  exit 0
fi
seen=false
# --raw also shows the modes: a po turned into a symlink or an executable is not a translation.
while IFS= read -r -d '' meta && IFS= read -r -d '' path; do
  seen=true
  if ! [[ "$meta" =~ ^:100644\ 100644\ [0-9a-f]+\ [0-9a-f]+\ M$ && "$path" =~ ^po/[A-Za-z]+([_@][A-Za-z]+)*\.po$ ]]; then
    echo true
    exit 0
  fi
done < <(git diff --raw --no-renames -z "$base"...HEAD)
# No change at all, or a failed diff: run everything.
if [ "$seen" = true ]; then echo false; else echo true; fi
