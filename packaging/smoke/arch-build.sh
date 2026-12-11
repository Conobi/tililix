#!/usr/bin/env bash
# Builds an Arch package from the release's rendered PKGBUILD, inside the Arch Linux ARM
# smoke container (run.sh starts it, network on, for the aarch64 Arch cells).
#
#   arch-build.sh tililix|tililix-bin
#
# Reads /dist/PKGBUILD-<pkg> and the release tarballs it checksums (the source tarball, the
# aarch64 binary tarball), builds as an unprivileged user the way arch.sh does on x86_64, with
# the GitHub release URL rewritten to a local file:// one, and leaves the package in /out.
# PKGEXT is forced to zst (Arch Linux ARM defaults to xz). The PKGBUILD may still download
# (Zig, crates): only the release tarballs are local.
set -euo pipefail

fail() { echo "arch-build.sh: $*" >&2; exit 1; }

pkg="${1:-}"
case "$pkg" in tililix | tililix-bin) ;; *) fail "usage: arch-build.sh tililix|tililix-bin" ;; esac
[ "${TILILIX_SMOKE_CONTAINER:-}" = 1 ] || fail "TILILIX_SMOKE_CONTAINER is not 1: run through packaging/smoke/run.sh"
[ "$(uname -m)" = aarch64 ] || fail "not an aarch64 machine"
pkgbuild="/dist/PKGBUILD-$pkg"
[ -f "$pkgbuild" ] || fail "missing $pkgbuild"

# The version is read as text: the PKGBUILD is only sourced after it passed this check.
version="$(sed -n 's/^pkgver=\(.*\)$/\1/p' "$pkgbuild")"
[[ "$version" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || fail "no plain pkgver in $pkgbuild: '$version'"
release_url="https://github.com/Conobi/tililix/releases/download/v$version"
grep -qF "$release_url" "$pkgbuild" || fail "$pkgbuild does not download from $release_url"

home=/home/builder
release=/srv/release
dir="$home/build/$pkg"
useradd --create-home --shell /bin/bash builder
install -d -m 755 "$release"
for f in "tililix-$version-src.tar.zst" "tililix-$version-aarch64-linux.tar.zst"; do
  [ -f "/dist/$f" ] && cp "/dist/$f" "$release/"
done
chmod -R a+rX "$release"
install -d -o builder -g builder "$dir" "$dir/out"
sed "s|$release_url|file://$release|g" "$pkgbuild" >"$dir/PKGBUILD"
chown builder:builder "$dir/PKGBUILD"

# makepkg cannot install dependencies for a non-root user: do it here, after a full upgrade.
(
  # shellcheck disable=SC1090,SC1091
  source "$dir/PKGBUILD"
  # shellcheck disable=SC2154
  pacman -Syu --noconfirm --needed base-devel "${depends[@]}" ${makedepends[@]+"${makedepends[@]}"}
)
runuser -u builder -- env HOME="$home" PKGDEST="$dir/out" PKGEXT=.pkg.tar.zst PACKAGER="Conobi <contact@cono.bi>" \
  TILILIX_VERSION="$version" bash -c "cd '$dir' && makepkg --noconfirm --nocheck"

built=("$dir"/out/"$pkg"-[0-9]*-aarch64.pkg.tar.zst)
[ "${#built[@]}" -eq 1 ] && [ -f "${built[0]}" ] || fail "expected one aarch64 package from makepkg, got: ${built[*]}"
cp "${built[0]}" /out/
ls -l /out
