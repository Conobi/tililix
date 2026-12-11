#!/usr/bin/env bash
# Renders the two AUR PKGBUILDs for a release and their .SRCINFO, inside the arch build
# image (makepkg refuses root, so .SRCINFO is generated as the `builder` user). Nothing is
# downloaded or built: the sums of the release tarballs are arguments. Both architectures
# are filled in (x86_64 and aarch64 Zig pins, both binary tarballs); the render itself always
# runs on x86_64, and what it writes does not depend on the machine.
# Output: OUTDIR/PKGBUILD-tililix{,-bin} and OUTDIR/SRCINFO-tililix{,-bin}.
# Usage: aur-render.sh VERSION SRC_SHA256 BIN_SHA256_X86_64 BIN_SHA256_AARCH64 OUTDIR [BASE_URL]
#   BASE_URL defaults to the GitHub release download URL; the tests pass file:///<dir>.
set -euo pipefail
# shellcheck source=packaging/build/common.sh
source "$(dirname "${BASH_SOURCE[0]}")/common.sh"
# The PKGBUILD downloads the pinned Zig of the architecture it is built on: fill both.
load_zig_pin x86_64
zig_sha_x86_64="$ZIG_SHA256" zig_url_x86_64="$ZIG_URL"
load_zig_pin aarch64
zig_sha_aarch64="$ZIG_SHA256" zig_url_aarch64="$ZIG_URL"

[ $# -ge 5 ] || die "usage: aur-render.sh VERSION SRC_SHA256 BIN_SHA256_X86_64 BIN_SHA256_AARCH64 OUTDIR [BASE_URL]"
TILILIX_VERSION="$1"
require_version
v="$TILILIX_VERSION" src_sha="$2" bin_sha_x86_64="$3" bin_sha_aarch64="$4" out="$5"
base_url="${6:-https://github.com/Conobi/tililix/releases/download/v$v}"
for pair in "SRC_SHA256:$src_sha" "BIN_SHA256_X86_64:$bin_sha_x86_64" "BIN_SHA256_AARCH64:$bin_sha_aarch64" \
  "ZIG_SHA256_x86_64:$zig_sha_x86_64" "ZIG_SHA256_aarch64:$zig_sha_aarch64"; do
  [[ "${pair#*:}" =~ ^[0-9a-f]{64}$ ]] || die "${pair%%:*} is not a sha256: '${pair#*:}'"
done
[[ "$base_url" =~ ^(https://|file:///)[A-Za-z0-9._/-]+$ ]] || die "unsafe BASE_URL: '$base_url'"
[ -d "$out" ] || die "no such directory: $out"
id builder >/dev/null 2>&1 || die "no 'builder' user: run inside the arch build image"

fill() { # template, output
  sed -e "s|@VERSION@|$v|g" -e "s|@BASE_URL@|$base_url|g" -e "s|@SHA256@|$src_sha|g" \
    -e "s|@SHA256_X86_64@|$bin_sha_x86_64|g" -e "s|@SHA256_AARCH64@|$bin_sha_aarch64|g" \
    -e "s|@ZIG_VERSION@|$ZIG_VERSION|g" \
    -e "s|@ZIG_URL_X86_64@|$zig_url_x86_64|g" -e "s|@ZIG_SHA256_X86_64@|$zig_sha_x86_64|g" \
    -e "s|@ZIG_URL_AARCH64@|$zig_url_aarch64|g" -e "s|@ZIG_SHA256_AARCH64@|$zig_sha_aarch64|g" \
    "$1" >"$2"
  if grep -q '@[A-Za-z0-9_]*@' "$2"; then die "unfilled token in $2"; fi
}

# expect_line SRCINFO LINE: the .SRCINFO must carry this exact (tab-indented) line.
expect_line() {
  grep -qxF "	$2" "$1" || die "${1##*/} lacks '$2'"
}

scratch="$(mktemp -d)"
trap 'rm -rf "$scratch"' EXIT
chmod 755 "$scratch"
for pkg in tililix tililix-bin; do
  rm -f "$out/PKGBUILD-$pkg" "$out/SRCINFO-$pkg"
  mkdir "$scratch/$pkg"
  fill "$ROOT/packaging/arch/$pkg/PKGBUILD" "$scratch/$pkg/PKGBUILD"
  chown -R builder:builder "$scratch/$pkg"
  runuser -u builder -- bash -c "cd '$scratch/$pkg' && makepkg --printsrcinfo" >"$scratch/SRCINFO-$pkg"
  info="$scratch/SRCINFO-$pkg"
  expect_line "$info" "pkgver = $v"
  expect_line "$info" "arch = x86_64"
  expect_line "$info" "arch = aarch64"
  if [ "$pkg" = tililix ]; then
    expect_line "$info" "sha256sums = $src_sha"
    expect_line "$info" "sha256sums_x86_64 = $zig_sha_x86_64"
    expect_line "$info" "sha256sums_aarch64 = $zig_sha_aarch64"
  else
    expect_line "$info" "sha256sums_x86_64 = $bin_sha_x86_64"
    expect_line "$info" "sha256sums_aarch64 = $bin_sha_aarch64"
  fi
  cp "$scratch/$pkg/PKGBUILD" "$out/PKGBUILD-$pkg"
  cp "$info" "$out/SRCINFO-$pkg"
done
echo "aur-render.sh: wrote PKGBUILD-* and SRCINFO-* for $v in $out"
