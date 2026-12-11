#!/usr/bin/env bash
# Unit tests for packaging/release/assemble.sh on a fake artifact tree: the thirteen assets and one
# SHA256SUMS come out; a missing arm asset or Flatpak bundle, an oversize package, a stale PKGBUILD checksum (either
# binary tarball's), an unfilled PKGBUILD token, a stale .SRCINFO checksum (either) and an unfilled .SRCINFO token each fail.
# Usage: packaging/tests/assemble.sh
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
asm="$root/packaging/release/assemble.sh"
# shellcheck source=packaging/build/common.sh
source "$root/packaging/build/common.sh"
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
v=1.2.3
fail=0

# A fresh artifact tree in $tmp/all, content = the file name.
tree() {
  rm -rf "$tmp/all" "$tmp/out"
  local d f spec
  for spec in "dist-deb-x86_64:$(deb_name $v x86_64)" "dist-deb-aarch64:$(deb_name $v aarch64)" \
    "dist-rpm-x86_64:$(rpm_name $v x86_64)" "dist-rpm-aarch64:$(rpm_name $v aarch64)" \
    "dist-arch-x86_64:$(tarball_name $v x86_64)" "dist-tarball-aarch64:$(tarball_name $v aarch64)" \
    "flatpak-x86_64:$(flatpak_name $v x86_64)" "flatpak-aarch64:$(flatpak_name $v aarch64)" \
    "dist-arch-x86_64:$(src_name $v)"; do
    d="$tmp/all/${spec%%:*}"
    f="${spec#*:}"
    mkdir -p "$d"
    printf '%s' "$f" >"$d/$f"
  done
  local src_sum bin_sum arm_sum
  src_sum="$(sha256sum "$tmp/all/dist-arch-x86_64/$(src_name $v)" | cut -d' ' -f1)"
  bin_sum="$(sha256sum "$tmp/all/dist-arch-x86_64/$(tarball_name $v x86_64)" | cut -d' ' -f1)"
  printf "pkgname=tililix\nsha256sums=('%s')\n" "$src_sum" >"$tmp/all/dist-arch-x86_64/PKGBUILD-tililix"
  arm_sum="$(sha256sum "$tmp/all/dist-tarball-aarch64/$(tarball_name $v aarch64)" | cut -d' ' -f1)"
  printf "pkgname=tililix-bin\nsha256sums_x86_64=('%s')\nsha256sums_aarch64=('%s')\n" "$bin_sum" "$arm_sum" >"$tmp/all/dist-arch-x86_64/PKGBUILD-tililix-bin"
  printf "pkgbase = tililix\n\tpkgver = %s\n\tsha256sums = %s\n" "$v" "$src_sum" >"$tmp/all/dist-arch-x86_64/SRCINFO-tililix"
  printf "pkgbase = tililix-bin\n\tpkgver = %s\n\tsha256sums_x86_64 = %s\n\tsha256sums_aarch64 = %s\n" "$v" "$bin_sum" "$arm_sum" >"$tmp/all/dist-arch-x86_64/SRCINFO-tililix-bin"
}
run() { "$asm" "$tmp/all" "$tmp/out" "$v" >/dev/null 2>&1; }
expect_fail() { # description
  if run; then echo "FAIL $1: succeeded"; fail=1; else echo "ok   $1"; fi
}

tree
if run; then
  expected="$(printf '%s\n' "$(deb_name $v x86_64)" "$(deb_name $v aarch64)" "$(rpm_name $v x86_64)" \
    "$(rpm_name $v aarch64)" "$(tarball_name $v x86_64)" "$(tarball_name $v aarch64)" \
    "$(flatpak_name $v x86_64)" "$(flatpak_name $v aarch64)" "$(src_name $v)" \
    PKGBUILD-tililix PKGBUILD-tililix-bin SRCINFO-tililix SRCINFO-tililix-bin)"
  actual="$(cut -d' ' -f3 "$tmp/out/SHA256SUMS")"
  if [ "$expected" = "$actual" ]; then echo "ok   SHA256SUMS lists the thirteen assets in order"; else
    echo "FAIL SHA256SUMS content:"; echo "$actual"; fail=1; fi
  if (cd "$tmp/out" && sha256sum -c --quiet SHA256SUMS); then echo "ok   SHA256SUMS verifies"; else
    echo "FAIL SHA256SUMS does not verify"; fail=1; fi
  if [ "$(find "$tmp/out" -type f | wc -l)" = 14 ]; then echo "ok   thirteen assets plus SHA256SUMS"; else
    echo "FAIL asset count"; fail=1; fi
else
  echo "FAIL assemble.sh on a complete tree"
  fail=1
fi

tree
rm "$tmp/all/dist-deb-aarch64/$(deb_name $v aarch64)"
expect_fail "a missing arm64 deb fails"

tree
rm "$tmp/all/dist-tarball-aarch64/$(tarball_name $v aarch64)"
expect_fail "a missing aarch64 tarball fails"

tree
rm "$tmp/all/flatpak-x86_64/$(flatpak_name $v x86_64)"
expect_fail "a missing x86_64 Flatpak bundle fails"

tree
rm "$tmp/all/flatpak-aarch64/$(flatpak_name $v aarch64)"
expect_fail "a missing aarch64 Flatpak bundle fails"

# The 20 MiB limit is the package host's; bundles are served from the release page only.
tree
truncate -s $((20 * 1024 * 1024 + 1)) "$tmp/all/flatpak-x86_64/$(flatpak_name $v x86_64)"
if run; then echo "ok   an oversize Flatpak bundle is not held to the package-host limit"; else
  echo "FAIL an oversize Flatpak bundle failed the size gate"; fail=1; fi

tree
truncate -s $((20 * 1024 * 1024 + 1)) "$tmp/all/dist-rpm-aarch64/$(rpm_name $v aarch64)"
expect_fail "an oversize rpm fails the size gate"

tree
printf 'changed' >"$tmp/all/dist-arch-x86_64/$(tarball_name $v x86_64)"
expect_fail "a PKGBUILD that does not match the tarball fails"

# A render made without the aarch64 tarball would leave its sum out of tililix-bin.
tree
printf "pkgname=tililix-bin\nsha256sums_x86_64=('%s')\n" "$(sha256sum "$tmp/all/dist-arch-x86_64/$(tarball_name $v x86_64)" | cut -d' ' -f1)" \
  >"$tmp/all/dist-arch-x86_64/PKGBUILD-tililix-bin"
expect_fail "a tililix-bin PKGBUILD without the aarch64 sum fails"

tree
printf "pkgbase = tililix-bin\n\tpkgver = %s\n\tsha256sums_x86_64 = %s\n" "$v" \
  "$(sha256sum "$tmp/all/dist-arch-x86_64/$(tarball_name $v x86_64)" | cut -d' ' -f1)" >"$tmp/all/dist-arch-x86_64/SRCINFO-tililix-bin"
expect_fail "a tililix-bin .SRCINFO without the aarch64 sum fails"

tree
printf 'changed' >"$tmp/all/dist-tarball-aarch64/$(tarball_name $v aarch64)"
expect_fail "a PKGBUILD that does not match the aarch64 tarball fails"

tree
printf "source=('@BASE_URL@/x')\n" >>"$tmp/all/dist-arch-x86_64/PKGBUILD-tililix"
expect_fail "an unfilled PKGBUILD token fails"

tree
printf "pkgbase = tililix-bin\n\tsha256sums = %s\n" "0000" >"$tmp/all/dist-arch-x86_64/SRCINFO-tililix-bin"
expect_fail "a .SRCINFO that does not match the tarball fails"

tree
printf "\tsource = @BASE_URL@/x\n" >>"$tmp/all/dist-arch-x86_64/SRCINFO-tililix"
expect_fail "an unfilled .SRCINFO token fails"

tree
mkdir "$tmp/out"
: >"$tmp/out/stray"
expect_fail "a non-empty output directory fails"
exit "$fail"
