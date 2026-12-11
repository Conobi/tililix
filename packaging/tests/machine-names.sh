#!/usr/bin/env bash
# Unit tests for the machine -> package-architecture mapping (packaging/build/common.sh),
# the per-arch Zig pin loader and install-rustup.sh's per-arch pins. `uname` is faked by a
# script first on PATH (FAKE_UNAME_M), so the real `uname -m` code path runs.
# Usage: packaging/tests/machine-names.sh   (run from anywhere)
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
mkdir "$tmp/bin"
# shellcheck disable=SC2016  # the fake uname must expand FAKE_UNAME_M itself
printf '#!/bin/sh\necho "$FAKE_UNAME_M"\n' >"$tmp/bin/uname"
chmod +x "$tmp/bin/uname"
export PATH="$tmp/bin:$PATH"
# shellcheck source=packaging/build/common.sh
source "$root/packaging/build/common.sh"

fail=0
expect() { # description expected actual
  if [ "$2" = "$3" ]; then
    echo "ok   $1"
  else
    echo "FAIL $1: expected '$2', got '$3'"
    fail=1
  fi
}
refuses() { # description command...
  local d="$1"
  shift
  if ("$@") >/dev/null 2>&1; then
    echo "FAIL $d: succeeded"
    fail=1
  else
    echo "ok   $d"
  fi
}

# machine_arch: uname spellings and explicit arguments
expect "machine_arch x86_64" x86_64 "$(FAKE_UNAME_M=x86_64 machine_arch)"
expect "machine_arch aarch64" aarch64 "$(FAKE_UNAME_M=aarch64 machine_arch)"
expect "machine_arch arm64 (uname spelling)" aarch64 "$(FAKE_UNAME_M=arm64 machine_arch)"
expect "machine_arch amd64 argument" x86_64 "$(machine_arch amd64)"
expect "machine_arch argument beats uname" aarch64 "$(FAKE_UNAME_M=x86_64 machine_arch aarch64)"
FAKE_UNAME_M=riscv64 refuses "machine_arch rejects riscv64 from uname" machine_arch
refuses "machine_arch rejects riscv64 argument" machine_arch riscv64

# format names
expect "deb_arch x86_64" amd64 "$(deb_arch x86_64)"
expect "deb_arch aarch64" arm64 "$(deb_arch aarch64)"
expect "rpm_arch x86_64" x86_64 "$(rpm_arch x86_64)"
expect "rpm_arch aarch64" aarch64 "$(rpm_arch aarch64)"
expect "tar_arch x86_64" x86_64 "$(tar_arch x86_64)"
expect "tar_arch aarch64" aarch64 "$(tar_arch aarch64)"

# asset names
expect "deb_name amd64" tililix_1.2.3_amd64.deb "$(deb_name 1.2.3 x86_64)"
expect "deb_name arm64" tililix_1.2.3_arm64.deb "$(deb_name 1.2.3 aarch64)"
expect "rpm_name x86_64" tililix-1.2.3-1.x86_64.rpm "$(rpm_name 1.2.3 x86_64)"
expect "rpm_name aarch64" tililix-1.2.3-1.aarch64.rpm "$(rpm_name 1.2.3 aarch64)"
expect "tarball_name x86_64" tililix-1.2.3-x86_64-linux.tar.zst "$(tarball_name 1.2.3 x86_64)"
expect "tarball_name aarch64" tililix-1.2.3-aarch64-linux.tar.zst "$(tarball_name 1.2.3 aarch64)"
expect "flatpak_name x86_64" tililix-1.2.3-x86_64.flatpak "$(flatpak_name 1.2.3 x86_64)"
expect "flatpak_name aarch64" tililix-1.2.3-aarch64.flatpak "$(flatpak_name 1.2.3 aarch64)"
expect "src_name" tililix-1.2.3-src.tar.zst "$(src_name 1.2.3)"
expect "deb_name follows the host" tililix_1.2.3_arm64.deb "$(FAKE_UNAME_M=aarch64 deb_name 1.2.3)"
expect "rpm_name follows the host" tililix-1.2.3-1.x86_64.rpm "$(FAKE_UNAME_M=x86_64 rpm_name 1.2.3)"

# per-arch Zig pin (sha256 typed here on purpose: a second copy of the pinned facts)
(load_zig_pin x86_64 && expect "zig sha x86_64" 3581863e3cbcfd0fce0efc682ce7e9e93da96668a977791d356a26d2a7e9b17a "$ZIG_SHA256") || fail=1
(load_zig_pin aarch64 && expect "zig sha aarch64" a1546d5646eb184437918d6635ca6b762a0e889eac09cef720ee7a1ed3fe7795 "$ZIG_SHA256") || fail=1
expect "zig url aarch64" "https://ziglang.org/download/0.17.1/zig-aarch64-linux-0.17.1.tar.xz" \
  "$(load_zig_pin aarch64 && echo "$ZIG_URL")"
expect "zig mirror aarch64" "https://pkg.hexops.org/zig/zig-aarch64-linux-0.17.1.tar.xz" \
  "$(load_zig_pin aarch64 && echo "$ZIG_MIRROR_URL")"
expect "zig url follows the host" "https://ziglang.org/download/0.17.1/zig-aarch64-linux-0.17.1.tar.xz" \
  "$(FAKE_UNAME_M=aarch64 load_zig_pin && echo "$ZIG_URL")"
refuses "load_zig_pin rejects riscv64" load_zig_pin riscv64

# install-rustup.sh picks the triple and the sha by host arch
rustup_env=(RUST_VERSION=1.95.0 RUSTUP_VERSION=1.29.3 RUSTUP_SHA256_X86_64=aaaa RUSTUP_SHA256_AARCH64=bbbb)
expect "rustup x86_64" "x86_64-unknown-linux-gnu aaaa" \
  "$(env "${rustup_env[@]}" FAKE_UNAME_M=x86_64 "$root/packaging/containers/install-rustup.sh" --print)"
expect "rustup aarch64" "aarch64-unknown-linux-gnu bbbb" \
  "$(env "${rustup_env[@]}" FAKE_UNAME_M=aarch64 "$root/packaging/containers/install-rustup.sh" --print)"
refuses "rustup rejects riscv64" env "${rustup_env[@]}" FAKE_UNAME_M=riscv64 \
  "$root/packaging/containers/install-rustup.sh" --print
# the real pins in both Containerfiles (published by rust-lang.org, checked 2026-12-08)
for cf in debian-13 fedora-43; do
  f="$root/packaging/containers/$cf.Containerfile"
  if grep -q '^ARG RUSTUP_SHA256_X86_64=b1c8cb14e30889e7e2999e6b69e62d9e9b9ffc0f4df8180564d306d9680e6c55$' "$f" &&
    grep -q '^ARG RUSTUP_SHA256_AARCH64=9f608c142e0e38a78957d0661ba1dfaf0b6fb37184cfaa4b9a0aa57af6184282$' "$f"; then
    echo "ok   $cf Containerfile carries both rustup pins"
  else
    echo "FAIL $cf Containerfile rustup pins"
    fail=1
  fi
done
# package.sh: Arch builds refuse on arm before touching anything, even with podman missing
mkdir "$tmp/dist"
: >"$tmp/dist/SHA256SUMS"
if (cd "$root" && FAKE_UNAME_M=aarch64 TILILIX_VERSION=1.2.3 TILILIX_DIST="$tmp/dist" \
  packaging/package.sh arch >/dev/null 2>&1); then
  echo "FAIL package.sh arch accepted on aarch64"
  fail=1
elif [ -e "$tmp/dist/SHA256SUMS" ]; then
  echo "ok   package.sh arch refused on aarch64, SHA256SUMS untouched"
else
  echo "FAIL package.sh arch deleted SHA256SUMS before refusing"
  fail=1
fi
exit "$fail"
