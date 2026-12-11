#!/usr/bin/env bash
# Runs COMMAND in the repository builder image as the calling user, on the host network, with this
# directory mounted read-only at /repo.
#
#   run-builder.sh [-v HOST:CONTAINER[:ro]]... [-e NAME[=VALUE]]... -- COMMAND [ARG...]
#
# CONTAINER_ENGINE picks podman or docker (default: podman when installed). BUILDER_REBUILD=1 rebuilds the image.
set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
engine="${CONTAINER_ENGINE:-$(command -v podman >/dev/null 2>&1 && echo podman || echo docker)}"
image=tililix-repos-builder
flags=()

while [ "$#" -gt 0 ]; do
  case "$1" in
    -v | -e) flags+=("$1" "$2"); shift 2 ;;
    --) shift; break ;;
    *) echo "run-builder.sh: unexpected argument '$1'" >&2; exit 2 ;;
  esac
done
[ "$#" -gt 0 ] || { echo "usage: run-builder.sh [-v ...] [-e ...] -- COMMAND..." >&2; exit 2; }

if [ "${BUILDER_REBUILD:-0}" = 1 ] || ! "$engine" image inspect "$image" >/dev/null 2>&1; then
  "$engine" build -q -t "$image" - < "$here/builder.Containerfile" >&2
fi

userns=()
[ "$engine" = podman ] && userns=(--userns=keep-id)
exec "$engine" run --rm --network=host "${userns[@]}" --user "$(id -u):$(id -g)" \
  -e HOME=/tmp -v "$here:/repo:ro" "${flags[@]}" "$image" "$@"
