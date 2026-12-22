#!/usr/bin/env bash
# Renders the two PKGBUILDs and their .SRCINFO for the release (aur-render.sh: GitHub release
# URLs; published to /dist/{PKGBUILD,SRCINFO}-tililix{,-bin} only once both packages built),
# then builds both with makepkg as the non-root `builder` user from a copy whose sources are
# file:///dist. The resulting *.pkg.tar.zst files are copied to /dist. Runs on x86_64 only (the
# packages built here are x86_64; the aarch64 ones are built and smoke-tested on arm). The
# aarch64 binary tarball must already be in /dist: tililix-bin's PKGBUILD checksums it.
set -euo pipefail
# shellcheck source=packaging/build/common.sh
source "$(dirname "${BASH_SOURCE[0]}")/common.sh"
require_version
[ "$(machine_arch)" = x86_64 ] || die "the Arch packages are built on x86_64 only"
v="$TILILIX_VERSION"
base_url="https://github.com/Conobi/tililix/releases/download/v$v"
src="/dist/$(src_name "$v")"
bin="/dist/$(tarball_name "$v" x86_64)"
bin_arm="/dist/$(tarball_name "$v" aarch64)"
[ -f "$src" ] && [ -f "$bin" ] || die "run src and tarball first ($src, $bin)"
[ -f "$bin_arm" ] || die "missing $bin_arm: tililix-bin's PKGBUILD checksums it (built by the aarch64 tarball job)"

# A failed run must leave no old or half-made output behind.
rm -f /dist/PKGBUILD-tililix /dist/PKGBUILD-tililix-bin /dist/SRCINFO-tililix /dist/SRCINFO-tililix-bin \
  "/dist/tililix-$v-1-x86_64.pkg.tar.zst" "/dist/tililix-bin-$v-1-x86_64.pkg.tar.zst"
filled="$(mktemp -d)"
"$ROOT/packaging/build/aur-render.sh" "$v" "$(sha256sum "$src" | cut -d' ' -f1)" \
  "$(sha256sum "$bin" | cut -d' ' -f1)" "$(sha256sum "$bin_arm" | cut -d' ' -f1)" "$filled"

home=/home/builder
for pkg in tililix tililix-bin; do
  dir="$home/build/$pkg"
  install -d -o builder -g builder "$dir" "$dir/out"
  sed "s|$base_url|file:///dist|g" "$filled/PKGBUILD-$pkg" >"$dir/PKGBUILD"
  chown builder:builder "$dir/PKGBUILD"
  # makepkg cannot install dependencies for a non-root user: do it here.
  (
    # shellcheck disable=SC1091
    source "$dir/PKGBUILD"
    # shellcheck disable=SC2154
    pacman -S --needed --noconfirm "${depends[@]}" ${makedepends[@]+"${makedepends[@]}"}
  )
  runuser -u builder -- env HOME="$home" PKGDEST="$dir/out" PACKAGER="Conobi <contact@cono.bi>" \
    TILILIX_VERSION="$v" TILILIX_PGO=require bash -c "cd '$dir' && makepkg --noconfirm --nocheck"
done
# Both built: publish.
cp "$home"/build/tililix/out/*.pkg.tar.zst "$home"/build/tililix-bin/out/*.pkg.tar.zst /dist/
cp "$filled"/PKGBUILD-tililix "$filled"/PKGBUILD-tililix-bin "$filled"/SRCINFO-tililix "$filled"/SRCINFO-tililix-bin /dist/
ls -l /dist/*.pkg.tar.zst
