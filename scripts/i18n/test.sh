#!/usr/bin/env bash
# Runs the translation-pipeline tests (pytest + hypothesis, offline).
# Without a test path among the arguments, the whole suite runs; other
# arguments (-q, -k EXPR, …) go to pytest as given.
set -euo pipefail
HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
has_path=0
for arg in "$@"; do
  case "$arg" in
    -*) ;;
    *) [ -e "${arg%%::*}" ] && has_path=1 ;;
  esac
done
[ "$has_path" -eq 1 ] || set -- "$HERE/tests" "$@"
exec uv run --python '>=3.12' --with pytest --with hypothesis --with polib --with jsonschema \
  -- pytest -p no:cacheprovider "$@"
