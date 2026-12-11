#!/usr/bin/env bash
# Renders both AUR PKGBUILDs (both architectures' sums) in the arch build image, checks the
# .SRCINFO, lints the PKGBUILDs with namcap, builds the x86_64 tililix-bin with makepkg from
# tarballs served over file://, lints and installs the result. The aarch64 side is only
# rendered here: it is built on arm by the smoke job.
# Default: a tiny fake release tree (seconds). --real DIST: the real tarballs in DIST (the
# source and both binary tarballs, from `packaging/package.sh tarball` on each arch); with BUILD_SRC=1 it also builds `tililix` from source,
# which compiles Zig and Rust (tens of minutes): the slow run, once per release.
# Usage: packaging/tests/aur-pkgbuild.sh [--real DIST]     (needs podman, zstd)
# Environment with --real: TILILIX_VERSION=X.Y.Z, optional BUILD_SRC=1.
set -euo pipefail

if [ "${1:-}" = --inner ]; then
  # --- inside the container, as root; /repo is read-only, /work is the scratch dir ---
  v="${TILILIX_VERSION:?}"
  home=/home/builder
  d=/work/dist
  # The Zig pins, read from the same file the renderer reads.
  ZIG_X86="$(sed -n 's/^ZIG_SHA256_x86_64=//p' /repo/packaging/zig.env)"
  ZIG_AARCH64="$(sed -n 's/^ZIG_SHA256_aarch64=//p' /repo/packaging/zig.env)"
  chmod -R a+rX /work
  sum() { sha256sum "$1" | cut -d' ' -f1; }
  install -d -m 777 /work/render
  /repo/packaging/build/aur-render.sh "$v" "$(sum "$d/tililix-$v-src.tar.zst")" \
    "$(sum "$d/tililix-$v-x86_64-linux.tar.zst")" "$(sum "$d/tililix-$v-aarch64-linux.tar.zst")" \
    /work/render file:///work/dist
  cd /work/render
  for pkg in tililix tililix-bin; do
    grep -qx '	arch = x86_64' "SRCINFO-$pkg"
    grep -qx '	arch = aarch64' "SRCINFO-$pkg"
  done
  grep -qx "	sha256sums = $(sum "$d/tililix-$v-src.tar.zst")" SRCINFO-tililix
  grep -qx "	sha256sums_x86_64 = $ZIG_X86" SRCINFO-tililix
  grep -qx "	sha256sums_aarch64 = $ZIG_AARCH64" SRCINFO-tililix
  grep -qx "	sha256sums_x86_64 = $(sum "$d/tililix-$v-x86_64-linux.tar.zst")" SRCINFO-tililix-bin
  grep -qx "	sha256sums_aarch64 = $(sum "$d/tililix-$v-aarch64-linux.tar.zst")" SRCINFO-tililix-bin
  grep -qx "	source_aarch64 = tililix-$v-aarch64-linux.tar.zst::file:///work/dist/tililix-$v-aarch64-linux.tar.zst" SRCINFO-tililix-bin
  grep -qx '	conflicts = tililix-bin' SRCINFO-tililix
  grep -qx '	provides = tililix' SRCINFO-tililix-bin
  grep -qx '	conflicts = tililix' SRCINFO-tililix-bin
  for pkg in tililix tililix-bin; do
    mkdir -p "/tmp/lint/$pkg"
    cp "PKGBUILD-$pkg" "/tmp/lint/$pkg/PKGBUILD"
    out="$(namcap "/tmp/lint/$pkg/PKGBUILD" 2>&1 || true)"
    printf '%s\n' "$out"
    if grep -q ' E: ' <<<"$out"; then echo "namcap: errors in PKGBUILD-$pkg" >&2; exit 1; fi
  done
  build() { # pkg: makepkg as builder (it refuses root), then lint
    local pkg="$1" dir="$home/build/$1"
    install -d -o builder -g builder "$dir" "$dir/out"
    cp "PKGBUILD-$pkg" "$dir/PKGBUILD"
    chown builder:builder "$dir/PKGBUILD"
    (
      # shellcheck disable=SC1090,SC1091
      source "$dir/PKGBUILD"
      # shellcheck disable=SC2154
      pacman -S --needed --noconfirm "${depends[@]}" ${makedepends[@]+"${makedepends[@]}"}
    )
    runuser -u builder -- env HOME="$home" PKGDEST="$dir/out" TILILIX_VERSION="$v" \
      bash -c "cd '$dir' && makepkg --noconfirm --nocheck"
    /repo/packaging/smoke/lint.sh arch "$(ls "$dir"/out/"$pkg"-[0-9]*.pkg.tar.zst)" /repo/packaging/lint-allow.txt
  }
  build tililix-bin
  if [ "${BUILD_SRC:-0}" = 1 ]; then build tililix; fi
  pacman -U --noconfirm "$home"/build/tililix-bin/out/tililix-bin-"$v"-1-x86_64.pkg.tar.zst
  command -v tililix
  pacman -Qi tililix-bin | grep -E '^(Provides|Conflicts With) +: tililix$'
  test -f /usr/share/licenses/tililix-bin/LICENSE -o -f /usr/share/licenses/tililix-bin/LICENSE.md
  echo "aur-pkgbuild: ok"
  exit 0
fi

root="$(git rev-parse --show-toplevel)"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
mkdir "$work/dist"
if [ "${1:-}" = --real ]; then
  real="$(cd "${2:?usage: aur-pkgbuild.sh --real DIST}" && pwd)"
  : "${TILILIX_VERSION:?set TILILIX_VERSION=X.Y.Z}"
  for f in "tililix-$TILILIX_VERSION-src.tar.zst" "tililix-$TILILIX_VERSION-x86_64-linux.tar.zst" \
    "tililix-$TILILIX_VERSION-aarch64-linux.tar.zst"; do
    [ -f "$real/$f" ] || { echo "aur-pkgbuild: $real/$f missing" >&2; exit 1; }
    cp "$real/$f" "$work/dist/"
  done
  build_src="${BUILD_SRC:-0}"
else
  TILILIX_VERSION=9.9.9
  for a in x86_64 aarch64; do
    name="tililix-$TILILIX_VERSION-$a-linux"
    mkdir -p "$work/fake/$name/bin" "$work/fake/$name/share/applications" "$work/fake/$name/share/doc/tililix"
    printf '#!/bin/sh\necho "tililix %s"\n' "$TILILIX_VERSION" >"$work/fake/$name/bin/tililix"
    chmod 755 "$work/fake/$name/bin/tililix"
    echo MIT >"$work/fake/$name/share/doc/tililix/LICENSE"
    printf '[Desktop Entry]\nType=Application\nName=Tililix\nExec=tililix\n' \
      >"$work/fake/$name/share/applications/bi.cono.tililix.Tililix.desktop"
    tar -C "$work/fake" -cf - "$name" | zstd -q -o "$work/dist/$name.tar.zst"
  done
  head -c 1024 /dev/urandom >"$work/dist/tililix-$TILILIX_VERSION-src.tar.zst" # only its sum is used
  build_src=0
fi
export TILILIX_VERSION
"$root/packaging/containers/build-image.sh" arch
podman run --rm -v "$root:/repo:ro" -v "$work:/work" \
  -e TILILIX_VERSION -e BUILD_SRC="$build_src" localhost/tililix-build-arch \
  bash /repo/packaging/tests/aur-pkgbuild.sh --inner
