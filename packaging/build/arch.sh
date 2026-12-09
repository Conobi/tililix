#!/usr/bin/env bash
# Fills the two PKGBUILD templates (GitHub release URLs; published to
# /dist/PKGBUILD-tililix{,-bin} only once both packages built), then builds both with makepkg
# as the non-root `builder` user from a copy whose sources are file:///dist.
# The resulting *.pkg.tar.zst files are copied to /dist.
set -euo pipefail
# shellcheck source=packaging/build/common.sh
source "$(dirname "${BASH_SOURCE[0]}")/common.sh"
require_version
# shellcheck source=packaging/zig.env
source "$ROOT/packaging/zig.env"
[ "$(machine_arch)" = x86_64 ] || die "the Arch packages are built on x86_64 only"
v="$TILILIX_VERSION"
base_url="https://github.com/Conobi/tililix/releases/download/v$v"
src="/dist/$(src_name "$v")"
bin="/dist/$(tarball_name "$v" x86_64)"
[ -f "$src" ] && [ -f "$bin" ] || die "run src and tarball first ($src, $bin)"

fill() { # template, main tarball, output
  sed -e "s|@VERSION@|$v|g" -e "s|@BASE_URL@|$base_url|g" \
    -e "s|@SHA256@|$(sha256sum "$2" | cut -d' ' -f1)|g" \
    -e "s|@ZIG_VERSION@|$ZIG_VERSION|g" -e "s|@ZIG_URL@|$ZIG_URL_x86_64|g" \
    -e "s|@ZIG_SHA256@|$ZIG_SHA256_x86_64|g" "$1" >"$3"
}
# A failed run must leave no old or half-made output behind.
rm -f /dist/PKGBUILD-tililix /dist/PKGBUILD-tililix-bin \
  "/dist/tililix-$v-1-x86_64.pkg.tar.zst" "/dist/tililix-bin-$v-1-x86_64.pkg.tar.zst"
filled="$(mktemp -d)"
fill "$ROOT/packaging/arch/tililix/PKGBUILD" "$src" "$filled/PKGBUILD-tililix"
fill "$ROOT/packaging/arch/tililix-bin/PKGBUILD" "$bin" "$filled/PKGBUILD-tililix-bin"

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
    TILILIX_VERSION="$v" bash -c "cd '$dir' && makepkg --noconfirm --nocheck"
done
# Both built: publish.
cp "$home"/build/tililix/out/*.pkg.tar.zst "$home"/build/tililix-bin/out/*.pkg.tar.zst /dist/
cp "$filled/PKGBUILD-tililix" "$filled/PKGBUILD-tililix-bin" /dist/
ls -l /dist/*.pkg.tar.zst
