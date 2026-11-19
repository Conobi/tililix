#!/usr/bin/env bash
# Builds release artifacts into $TILILIX_DIST (default <repo>/dist) from HEAD:
# the source tarball on the host, everything else inside the build containers
# (podman). `all` also writes SHA256SUMS. Entry point of `nix run .#package`.
# Usage: package.sh <deb|rpm|tarball|src|arch|all>
# Environment: TILILIX_VERSION=X.Y.Z (required), TILILIX_DIST, REBUILD_IMAGES=1.
set -euo pipefail

root="$(git rev-parse --show-toplevel)"
what="${1:?usage: package.sh <deb|rpm|tarball|src|arch|all>}"
: "${TILILIX_VERSION:?set TILILIX_VERSION=X.Y.Z}"
TILILIX_DIST="${TILILIX_DIST:-$root/dist}"
export TILILIX_VERSION TILILIX_DIST
mkdir -p "$TILILIX_DIST"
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
src_out=("tililix-$v-src.tar.zst")
tarball_out=("tililix-$v-x86_64-linux.tar.zst")
deb_out=("tililix_${v}_amd64.deb")
rpm_out=("tililix-$v-1.x86_64.rpm")
arch_out=(PKGBUILD-tililix PKGBUILD-tililix-bin "tililix-$v-1-x86_64.pkg.tar.zst"
  "tililix-bin-$v-1-x86_64.pkg.tar.zst")
case "$what" in
  src) stale=("${src_out[@]}") ;;
  tarball) stale=("${src_out[@]}" "${tarball_out[@]}") ;;
  deb) stale=("${src_out[@]}" "${deb_out[@]}") ;;
  rpm) stale=("${src_out[@]}" "${rpm_out[@]}") ;;
  arch) stale=("${src_out[@]}" "${tarball_out[@]}" "${arch_out[@]}") ;;
  all) stale=("${src_out[@]}" "${tarball_out[@]}" "${deb_out[@]}" "${rpm_out[@]}" "${arch_out[@]}") ;;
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
    do_src; do_tarball; do_deb; do_rpm; do_arch
    (
      cd "$TILILIX_DIST"
      sha256sum "tililix_${TILILIX_VERSION}_amd64.deb" \
        "tililix-${TILILIX_VERSION}-1.x86_64.rpm" \
        "tililix-${TILILIX_VERSION}-x86_64-linux.tar.zst" \
        "tililix-${TILILIX_VERSION}-src.tar.zst" \
        PKGBUILD-tililix PKGBUILD-tililix-bin >SHA256SUMS
    )
    ;;
  *) echo "package.sh: unknown target '$what'" >&2; exit 2 ;;
esac
echo "package.sh: done, see $TILILIX_DIST"
