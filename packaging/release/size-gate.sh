#!/usr/bin/env bash
# Fails when a package the repositories will serve (.deb, .rpm, binary tarball) is
# larger than 20 MiB: the package host rejects files over 25 MiB. The source
# tarball (it carries Ghostty) is not served and is not checked.
# Usage: size-gate.sh DIR
set -euo pipefail

dir="${1:?usage: size-gate.sh DIR}"
limit=$((20 * 1024 * 1024))
checked=0
bad=0
shopt -s nullglob
for f in "$dir"/*.deb "$dir"/*.rpm "$dir"/*-linux.tar.zst; do
  size="$(stat -c %s -- "$f")"
  checked=$((checked + 1))
  if [ "$size" -gt "$limit" ]; then
    echo "size-gate: ${f##*/} is $size bytes, over the $limit byte limit" >&2
    bad=1
  else
    echo "size-gate: ${f##*/} $size bytes ok"
  fi
done
[ "$checked" -gt 0 ] || { echo "size-gate: no package in $dir" >&2; exit 1; }
exit "$bad"
