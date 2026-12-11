#!/usr/bin/env bash
# Builds release artifacts into $TILILIX_DIST (default <repo>/dist) from HEAD:
# the source tarball on the host, everything else inside the build containers
# (podman), named for this machine's architecture (x86_64 or aarch64, see
# packaging/build/common.sh). `arch` is x86_64-only and needs the aarch64 tarball already in
# TILILIX_DIST (the PKGBUILD of tililix-bin carries its sum; CI downloads the arm job's), so
# `all`, which builds for one machine only, leaves Arch out. `all` also writes SHA256SUMS.
# Entry point of `nix run .#package`.
# Usage: package.sh <deb|rpm|tarball|src|arch|all>
# Environment: TILILIX_VERSION=X.Y.Z (required), TILILIX_DIST, REBUILD_IMAGES=1.
set -euo pipefail

root="$(git rev-parse --show-toplevel)"
# shellcheck source=packaging/build/common.sh
source "$root/packaging/build/common.sh"
what="${1:?usage: package.sh <deb|rpm|tarball|src|arch|all>}"
: "${TILILIX_VERSION:?set TILILIX_VERSION=X.Y.Z}"
TILILIX_DIST="${TILILIX_DIST:-$root/dist}"
export TILILIX_VERSION TILILIX_DIST
machine="$(machine_arch)"
if [ "$what" = arch ] && [ "$machine" != x86_64 ]; then
  die "the Arch packages are built on x86_64 only (this is $machine)"
fi
mkdir -p "$TILILIX_DIST"
if [ "$what" = arch ] && [ ! -f "$TILILIX_DIST/$(tarball_name "$TILILIX_VERSION" aarch64)" ]; then
  die "the Arch PKGBUILDs carry the aarch64 tarball's sum: put $(tarball_name "$TILILIX_VERSION" aarch64) in $TILILIX_DIST first (the aarch64 tarball job builds it)"
fi
if [ "$what" != src ]; then
  command -v podman >/dev/null 2>&1 ||
    { echo "package.sh: podman not found (owner prerequisite: sudo pacman -S podman)" >&2; exit 2; }
fi
build="$root/packaging/build"
containers="$root/packaging/containers"

in_container() { # target, script
  "$containers/build-image.sh" "$1"
  "$containers/run.sh" "$1" "packaging/build/$2"
}

# A failed build must never leave an old artifact (or checksum list) that looks
# valid: every output of the requested target is deleted before anything runs.
v="$TILILIX_VERSION"
src_out=("$(src_name "$v")")
tarball_out=("$(tarball_name "$v")")
deb_out=("$(deb_name "$v")")
rpm_out=("$(rpm_name "$v")")
arch_out=(PKGBUILD-tililix PKGBUILD-tililix-bin SRCINFO-tililix SRCINFO-tililix-bin
  "tililix-$v-1-x86_64.pkg.tar.zst" "tililix-bin-$v-1-x86_64.pkg.tar.zst")
all_out=("${src_out[@]}" "${tarball_out[@]}" "${deb_out[@]}" "${rpm_out[@]}")
case "$what" in
  src) stale=("${src_out[@]}") ;;
  tarball) stale=("${src_out[@]}" "${tarball_out[@]}") ;;
  deb) stale=("${src_out[@]}" "${deb_out[@]}") ;;
  rpm) stale=("${src_out[@]}" "${rpm_out[@]}") ;;
  arch) stale=("${src_out[@]}" "${tarball_out[@]}" "${arch_out[@]}") ;;
  all) stale=("${all_out[@]}") ;;
  *) echo "package.sh: unknown target '$what'" >&2; exit 2 ;;
esac
(cd "$TILILIX_DIST" && rm -f SHA256SUMS "${stale[@]}")

do_src() { "$build/src.sh"; }
do_tarball() { in_container debian-13 tarball.sh; }
do_deb() { in_container debian-13 deb.sh; }
do_rpm() { in_container fedora-43 rpm.sh; }
do_arch() { in_container arch arch.sh; }

case "$what" in
  src) do_src ;;
  tarball) do_src; do_tarball ;;
  deb) do_src; do_deb ;;
  rpm) do_src; do_rpm ;;
  arch) do_src; do_tarball; do_arch ;;
  all)
    do_src; do_tarball; do_deb; do_rpm
    sums=("${deb_out[@]}" "${rpm_out[@]}" "${tarball_out[@]}" "${src_out[@]}")
    (cd "$TILILIX_DIST" && sha256sum -- "${sums[@]}" >SHA256SUMS)
    ;;
  *) echo "package.sh: unknown target '$what'" >&2; exit 2 ;;
esac
echo "package.sh: done, see $TILILIX_DIST"
