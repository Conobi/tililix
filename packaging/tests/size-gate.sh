#!/usr/bin/env bash
# Unit tests for packaging/release/size-gate.sh: exactly 20 MiB passes, one byte more fails
# for each served format, the source tarball is exempt, an empty directory is an error.
# Usage: packaging/tests/size-gate.sh
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
gate="$root/packaging/release/size-gate.sh"
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
limit=$((20 * 1024 * 1024))
fail=0
check() { # description expected-exit dir
  local code=0
  "$gate" "$3" >/dev/null 2>&1 || code=$?
  if [ "$code" = "$2" ]; then echo "ok   $1"; else echo "FAIL $1: exit $code, expected $2"; fail=1; fi
}
fresh() { rm -rf "$tmp/d"; mkdir "$tmp/d"; }

fresh
truncate -s "$limit" "$tmp/d/tililix_1.0.0_amd64.deb"
truncate -s "$limit" "$tmp/d/tililix-1.0.0-1.aarch64.rpm"
truncate -s "$limit" "$tmp/d/tililix-1.0.0-aarch64-linux.tar.zst"
check "exactly 20 MiB passes" 0 "$tmp/d"

for name in tililix_1.0.0_arm64.deb tililix-1.0.0-1.x86_64.rpm tililix-1.0.0-x86_64-linux.tar.zst; do
  fresh
  truncate -s "$((limit + 1))" "$tmp/d/$name"
  check "one byte over fails: $name" 1 "$tmp/d"
done

fresh
truncate -s 1M "$tmp/d/tililix_1.0.0_amd64.deb"
truncate -s 40M "$tmp/d/tililix-1.0.0-src.tar.zst"
check "the source tarball is exempt" 0 "$tmp/d"

fresh
: >"$tmp/d/SHA256SUMS"
check "no package at all fails" 1 "$tmp/d"
exit "$fail"
