#!/usr/bin/env bash
# Checks that a failing package build leaves no stale artifact or SHA256SUMS:
# a fake `podman` that always fails stands in for the container runtime.
# Usage: packaging/tests/stale-outputs.sh   (needs git; run from the repo)
set -euo pipefail

root="$(git rev-parse --show-toplevel)"
# shellcheck source=packaging/build/common.sh
source "$root/packaging/build/common.sh"
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
mkdir "$tmp/bin" "$tmp/dist"
printf '#!/bin/sh\nexit 1\n' >"$tmp/bin/podman"
chmod +x "$tmp/bin/podman"

v=0.0.1
deb="$(deb_name "$v")"
rpm="$(rpm_name "$v")"
tarball="$(tarball_name "$v")"
all=("$deb" "$rpm" "$tarball" PKGBUILD-tililix PKGBUILD-tililix-bin SRCINFO-tililix SRCINFO-tililix-bin
  "tililix-$v-1-x86_64.pkg.tar.zst" "tililix-bin-$v-1-x86_64.pkg.tar.zst" SHA256SUMS)
# What each target is expected to delete (its own outputs plus SHA256SUMS).
declare -A own=(
  [deb]="$deb SHA256SUMS"
  [rpm]="$rpm SHA256SUMS"
  [tarball]="$tarball SHA256SUMS"
  [arch]="$tarball PKGBUILD-tililix PKGBUILD-tililix-bin SRCINFO-tililix SRCINFO-tililix-bin tililix-$v-1-x86_64.pkg.tar.zst tililix-bin-$v-1-x86_64.pkg.tar.zst SHA256SUMS")
targets=(deb rpm tarball)
# The Arch packages are built on x86_64 only (the archlinux image has no arm64 variant).
if [ "$(machine_arch)" = x86_64 ]; then targets+=(arch); fi
fail=0
for target in "${targets[@]}"; do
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
# On arm, `package.sh arch` must refuse up front and delete nothing.
if [ "$(machine_arch)" != x86_64 ]; then
  : >"$tmp/dist/SHA256SUMS"
  if PATH="$tmp/bin:$PATH" TILILIX_VERSION=$v TILILIX_DIST="$tmp/dist" "$root/packaging/package.sh" arch >/dev/null 2>&1; then
    echo "FAIL arch: accepted on $(machine_arch)"
    fail=1
  else
    echo "ok   arch: refused on $(machine_arch)"
  fi
fi
exit "$fail"
