#!/usr/bin/env bash
# Fills the two PKGBUILD templates (GitHub release URLs, written to
# /dist/PKGBUILD-tililix{,-bin} for the release), then builds both with makepkg
# as the non-root `builder` user from a copy whose sources are file:///dist.
# The resulting *.pkg.tar.zst files are copied to /dist.
set -euo pipefail
# shellcheck source=packaging/build/common.sh
source "$(dirname "${BASH_SOURCE[0]}")/common.sh"
require_version
# shellcheck source=packaging/zig.env
source "$ROOT/packaging/zig.env"
v="$TILILIX_VERSION"
base_url="https://github.com/Conobi/tililix/releases/download/v$v"
src="/dist/tililix-$v-src.tar.zst"
bin="/dist/tililix-$v-x86_64-linux.tar.zst"
[ -f "$src" ] && [ -f "$bin" ] || die "run src and tarball first ($src, $bin)"

fill() { # template, main tarball, output
  sed -e "s|@VERSION@|$v|g" -e "s|@BASE_URL@|$base_url|g" \
    -e "s|@SHA256@|$(sha256sum "$2" | cut -d' ' -f1)|g" \
    -e "s|@ZIG_VERSION@|$ZIG_VERSION|g" -e "s|@ZIG_URL@|$ZIG_URL|g" \
    -e "s|@ZIG_SHA256@|$ZIG_SHA256|g" "$1" >"$3"
}
fill "$ROOT/packaging/arch/tililix/PKGBUILD" "$src" /dist/PKGBUILD-tililix
fill "$ROOT/packaging/arch/tililix-bin/PKGBUILD" "$bin" /dist/PKGBUILD-tililix-bin

home=/home/builder
for pkg in tililix tililix-bin; do
  dir="$home/build/$pkg"
  install -d -o builder -g builder "$dir" "$dir/out"
  sed "s|$base_url|file:///dist|g" "/dist/PKGBUILD-$pkg" >"$dir/PKGBUILD"
  chown builder:builder "$dir/PKGBUILD"
  # makepkg cannot install dependencies for a non-root user: do it here.
  (
    # shellcheck disable=SC1091
    source "$dir/PKGBUILD"
    # shellcheck disable=SC2154
    pacman -S --needed --noconfirm "${depends[@]}" ${makedepends[@]+"${makedepends[@]}"}
  )
  runuser -u builder -- env HOME="$home" PKGDEST="$dir/out" PACKAGER="Conobi <contact@cono.bi>" \
    TILILIX_VERSION="$v" bash -c "cd '$dir' && makepkg --noconfirm --nocheck"
  cp "$dir"/out/*.pkg.tar.zst /dist/
done
ls -l /dist/*.pkg.tar.zst
