#!/usr/bin/env bash
# Checks that a failing package build leaves no stale artifact or SHA256SUMS:
# a fake `podman` that always fails stands in for the container runtime.
# Usage: packaging/tests/stale-outputs.sh   (needs git; run from the repo)
set -euo pipefail

root="$(git rev-parse --show-toplevel)"
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
mkdir "$tmp/bin" "$tmp/dist"
printf '#!/bin/sh\nexit 1\n' >"$tmp/bin/podman"
chmod +x "$tmp/bin/podman"

v=0.0.1
all=("tililix_${v}_amd64.deb" "tililix-$v-1.x86_64.rpm" "tililix-$v-x86_64-linux.tar.zst"
  PKGBUILD-tililix PKGBUILD-tililix-bin "tililix-$v-1-x86_64.pkg.tar.zst"
  "tililix-bin-$v-1-x86_64.pkg.tar.zst" SHA256SUMS)
# What each target is expected to delete (its own outputs plus SHA256SUMS).
declare -A own=(
  [deb]="tililix_${v}_amd64.deb SHA256SUMS"
  [rpm]="tililix-$v-1.x86_64.rpm SHA256SUMS"
  [tarball]="tililix-$v-x86_64-linux.tar.zst SHA256SUMS"
  [arch]="tililix-$v-x86_64-linux.tar.zst PKGBUILD-tililix PKGBUILD-tililix-bin tililix-$v-1-x86_64.pkg.tar.zst tililix-bin-$v-1-x86_64.pkg.tar.zst SHA256SUMS")
fail=0
for target in deb rpm tarball arch; do
  for f in "${all[@]}"; do : >"$tmp/dist/$f"; done
  # The source tarball is built on the host before podman is reached; it is not stale.
  if PATH="$tmp/bin:$PATH" TILILIX_VERSION=$v TILILIX_RELEASE_DATE=2026-11-19 \
    TILILIX_DIST="$tmp/dist" "$root/packaging/package.sh" "$target" >/dev/null 2>&1; then
    echo "FAIL $target: package.sh succeeded with a failing podman"
    fail=1
  fi
  left=""
  for f in ${own[$target]}; do
    if [ -e "$tmp/dist/$f" ]; then left="$left $f"; fi
  done
  if [ -n "$left" ]; then
    echo "FAIL $target: stale files left:$left"
    fail=1
  else
    echo "ok   $target: no stale output"
  fi
done
exit "$fail"
