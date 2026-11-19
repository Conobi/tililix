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

# Release build of the binary with the pinned lockfile.
build_release() {
  (cd "$ROOT" && cargo build --release --locked -p tililix-gtk)
}
