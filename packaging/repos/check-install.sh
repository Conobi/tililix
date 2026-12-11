#!/usr/bin/env bash
# Install tililix VERSION from the repository served at BASE_URL in a fresh IMAGE container; with PREV_PACKAGE
# (a .deb or .rpm of an older release) also check the upgrade from it. Production BASE_URL is
# https://tililix.cono.bi; other URLs rewrite the client files to point at them.
#
#   check-install.sh IMAGE BASE_URL VERSION [PREV_PACKAGE]
set -euo pipefail

[ "$#" -ge 3 ] || { echo "usage: check-install.sh IMAGE BASE_URL VERSION [PREV_PACKAGE]" >&2; exit 2; }
image="$1" base="$2" version="$3" prev="${4:-}"
here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
engine="${CONTAINER_ENGINE:-$(command -v podman >/dev/null 2>&1 && echo podman || echo docker)}"
# The committed public key, which the served gpg.key must equal (CHECK_KEY overrides it, for tests).
key="$(realpath "${CHECK_KEY:-$here/tililix.asc}")"
run() { "$engine" run --rm --network=host -v "$here:/repo:ro" -v "$key:/key.asc:ro" "$@"; }

echo "== fresh install on $image"
run -e BASE="$base" -e VERSION="$version" "$image" sh /repo/container-check.sh
if [ -n "$prev" ]; then
  echo "== upgrade on $image from $(basename "$prev")"
  run -v "$(dirname "$(realpath "$prev")"):/prev:ro" -e PREV="$(basename "$prev")" \
    -e BASE="$base" -e VERSION="$version" "$image" sh /repo/container-check.sh
fi
