#!/usr/bin/env bash
# Renders the two AUR PKGBUILDs for a release and their .SRCINFO, inside the arch build
# image (makepkg refuses root, so .SRCINFO is generated as the `builder` user). Nothing is
# downloaded or built: the sums of the release tarballs are arguments.
# Output: OUTDIR/PKGBUILD-tililix{,-bin} and OUTDIR/SRCINFO-tililix{,-bin}.
# Usage: aur-render.sh VERSION SRC_SHA256 BIN_SHA256 OUTDIR [BASE_URL]
#   BASE_URL defaults to the GitHub release download URL; the tests pass file:///<dir>.
set -euo pipefail
# shellcheck source=packaging/build/common.sh
source "$(dirname "${BASH_SOURCE[0]}")/common.sh"
# The Arch packages are x86_64 only: the PKGBUILD downloads that architecture's pinned Zig.
load_zig_pin x86_64

[ $# -ge 4 ] || die "usage: aur-render.sh VERSION SRC_SHA256 BIN_SHA256 OUTDIR [BASE_URL]"
TILILIX_VERSION="$1"
require_version
v="$TILILIX_VERSION" src_sha="$2" bin_sha="$3" out="$4"
base_url="${5:-https://github.com/Conobi/tililix/releases/download/v$v}"
[[ "$src_sha" =~ ^[0-9a-f]{64}$ ]] || die "SRC_SHA256 is not a sha256: '$src_sha'"
[[ "$bin_sha" =~ ^[0-9a-f]{64}$ ]] || die "BIN_SHA256 is not a sha256: '$bin_sha'"
[[ "$base_url" =~ ^(https://|file:///)[A-Za-z0-9._/-]+$ ]] || die "unsafe BASE_URL: '$base_url'"
[ -d "$out" ] || die "no such directory: $out"
id builder >/dev/null 2>&1 || die "no 'builder' user: run inside the arch build image"

fill() { # template, main tarball sha256, output
  sed -e "s|@VERSION@|$v|g" -e "s|@BASE_URL@|$base_url|g" -e "s|@SHA256@|$2|g" \
    -e "s|@ZIG_VERSION@|$ZIG_VERSION|g" -e "s|@ZIG_URL@|$ZIG_URL|g" \
    -e "s|@ZIG_SHA256@|$ZIG_SHA256|g" "$1" >"$3"
  if grep -q '@[A-Za-z0-9_]*@' "$3"; then die "unfilled token in $3"; fi
}

scratch="$(mktemp -d)"
trap 'rm -rf "$scratch"' EXIT
chmod 755 "$scratch"
for pkg in tililix tililix-bin; do
  sum="$src_sha"
  [ "$pkg" = tililix-bin ] && sum="$bin_sha"
  rm -f "$out/PKGBUILD-$pkg" "$out/SRCINFO-$pkg"
  mkdir "$scratch/$pkg"
  fill "$ROOT/packaging/arch/$pkg/PKGBUILD" "$sum" "$scratch/$pkg/PKGBUILD"
  chown -R builder:builder "$scratch/$pkg"
  runuser -u builder -- bash -c "cd '$scratch/$pkg' && makepkg --printsrcinfo" >"$scratch/SRCINFO-$pkg"
  grep -qx "	pkgver = $v" "$scratch/SRCINFO-$pkg" || die "SRCINFO-$pkg has no pkgver = $v"
  grep -qx "	sha256sums = $sum" "$scratch/SRCINFO-$pkg" || die "SRCINFO-$pkg lacks the tarball sum"
  cp "$scratch/$pkg/PKGBUILD" "$out/PKGBUILD-$pkg"
  cp "$scratch/SRCINFO-$pkg" "$out/SRCINFO-$pkg"
done
echo "aur-render.sh: wrote PKGBUILD-* and SRCINFO-* for $v in $out"
