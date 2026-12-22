#!/usr/bin/env bash
# Helpers shared by packaging/build/*.sh. Sourced, never executed.
# shellcheck shell=bash

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
export APP_ID="bi.cono.tililix.Tililix"

die() {
  echo "${0##*/}: $*" >&2
  exit 1
}

# Exports TILILIX_VERSION after checking it is a plain release number.
require_version() {
  [[ "${TILILIX_VERSION:-}" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] ||
    die "TILILIX_VERSION must be X.Y.Z, got '${TILILIX_VERSION:-}'"
  export TILILIX_VERSION
}

# YYYY-MM-DD: $TILILIX_RELEASE_DATE, else the source tarball's .release-date,
# else the HEAD commit date. Fixed per release so builds are repeatable.
release_date() {
  local date_str="${TILILIX_RELEASE_DATE:-}"
  if [ -z "$date_str" ] && [ -f "$ROOT/.release-date" ]; then
    date_str="$(<"$ROOT/.release-date")"
  fi
  if [ -z "$date_str" ]; then
    date_str="$(git -C "$ROOT" log -1 --format=%cs 2>/dev/null || true)"
  fi
  [[ "$date_str" =~ ^[0-9]{4}-[0-9]{2}-[0-9]{2}$ ]] ||
    die "no release date: set TILILIX_RELEASE_DATE=YYYY-MM-DD"
  printf '%s\n' "$date_str"
}

# Midnight UTC of the release date, for archive timestamps.
source_date_epoch() {
  date -u -d "$(release_date) 00:00:00" +%s
}

# Directory holding target/release/tililix.
target_dir() {
  printf '%s\n' "${CARGO_TARGET_DIR:-$ROOT/target}"
}

# Release build of the binary with the pinned lockfile, profile-guided (scripts/pgo.sh).
# A package of ours must not ship without the profile: TILILIX_PGO=require unless set.
build_release() {
  (cd "$ROOT" && TILILIX_PGO="${TILILIX_PGO:-require}" scripts/pgo.sh build --locked)
}


# Normalised machine architecture: x86_64 or aarch64. Argument (or `uname -m`)
# accepts the spellings amd64 and arm64; anything else is refused, so an
# unsupported machine can never produce a mislabelled package.
machine_arch() {
  local m="${1:-$(uname -m)}"
  case "$m" in
    x86_64 | amd64) echo x86_64 ;;
    aarch64 | arm64) echo aarch64 ;;
    *) die "unsupported machine '$m' (x86_64 and aarch64 only)" ;;
  esac
}

# Debian's name for the architecture (amd64, arm64). Optional argument: see machine_arch.
deb_arch() {
  local a
  a="$(machine_arch "${1:-}")" || return 1
  case "$a" in x86_64) echo amd64 ;; aarch64) echo arm64 ;; esac
}

# RPM's name for the architecture (x86_64, aarch64). Optional argument: see machine_arch.
rpm_arch() {
  machine_arch "${1:-}"
}

# The name used in the binary tarball (kernel/Rust spelling). Optional argument: see machine_arch.
tar_arch() {
  machine_arch "${1:-}"
}

# deb_name X.Y.Z [ARCH]: file name of the .deb for ARCH (default: this machine).
deb_name() {
  local a
  a="$(deb_arch "${2:-}")" || return 1
  printf 'tililix_%s_%s.deb\n' "$1" "$a"
}

# rpm_name X.Y.Z [ARCH]: file name of the .rpm (release 1) for ARCH.
rpm_name() {
  local a
  a="$(rpm_arch "${2:-}")" || return 1
  printf 'tililix-%s-1.%s.rpm\n' "$1" "$a"
}

# tarball_name X.Y.Z [ARCH]: file name of the relocatable binary tarball for ARCH.
tarball_name() {
  local a
  a="$(tar_arch "${2:-}")" || return 1
  printf 'tililix-%s-%s-linux.tar.zst\n' "$1" "$a"
}

# flatpak_name X.Y.Z [ARCH]: file name of the Flatpak bundle for ARCH.
flatpak_name() {
  local a
  a="$(machine_arch "${2:-}")" || return 1
  printf 'tililix-%s-%s.flatpak\n' "$1" "$a"
}

# File name of the source tarball (the same for every architecture).
src_name() {
  printf 'tililix-%s-src.tar.zst\n' "$1"
}

# load_zig_pin [ARCH]: exports ZIG_VERSION, ZIG_SHA256, ZIG_URL and ZIG_MIRROR_URL
# from the ZIG_*_<arch> keys of packaging/zig.env; a missing key is fatal.
load_zig_pin() {
  local a key var
  a="$(machine_arch "${1:-}")" || return 1
  # shellcheck source=packaging/zig.env
  source "$ROOT/packaging/zig.env"
  for key in SHA256 URL MIRROR_URL; do
    var="ZIG_${key}_${a}"
    [ -n "${!var:-}" ] || die "packaging/zig.env has no $var"
    export "ZIG_$key=${!var}"
  done
  export ZIG_VERSION
}
