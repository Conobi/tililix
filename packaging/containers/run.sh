#!/usr/bin/env bash
# Runs a command inside tililix-build-<target> on a fresh unpack of the source
# tarball, so packages are built from the released source and never from the
# working tree. dist (read-write at /dist) must hold tililix-<ver>-src.tar.zst.
# Cargo's registry and Zig's package cache live in an anonymous volume that
# `--rm` deletes with the container: nothing is kept between runs.
# Usage: run.sh <target> <command...>      (cwd inside = /work)
# Environment: TILILIX_VERSION (required), TILILIX_DIST.
set -euo pipefail

target="${1:?usage: run.sh <target> <command...>}"
shift
: "${TILILIX_VERSION:?set TILILIX_VERSION=X.Y.Z}"
dist="${TILILIX_DIST:?set TILILIX_DIST}"
tarball="tililix-$TILILIX_VERSION-src.tar.zst"
[ -f "$dist/$tarball" ] || { echo "run: $dist/$tarball missing; run src first" >&2; exit 1; }

exec podman run --rm \
  -v "$dist:/dist" \
  -v /cache \
  -e TILILIX_VERSION -e CARGO_HOME=/cache/cargo -e ZIG_GLOBAL_CACHE_DIR=/cache/zig \
  "localhost/tililix-build-$target" \
  bash -euo pipefail -c '
    mkdir /work
    tar --zstd -xf "/dist/$0" --strip-components=1 -C /work
    cd /work
    exec "$@"' "$tarball" "$@"
