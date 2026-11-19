#!/usr/bin/env bash
# Installs the pinned Zig into DEST inside a build image: downloads ZIG_URL,
# falls back to ZIG_MIRROR_URL (same file), verifies ZIG_SHA256 and the version.
# Environment: ZIG_VERSION ZIG_SHA256 ZIG_URL ZIG_MIRROR_URL (from packaging/zig.env).
# Usage: install-zig.sh DEST
set -euo pipefail

dest="${1:?usage: install-zig.sh DEST}"
: "${ZIG_VERSION:?}" "${ZIG_SHA256:?}" "${ZIG_URL:?}" "${ZIG_MIRROR_URL:?}"
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT

fetch() {
  curl -fsSL --retry 3 -o "$tmp/zig.tar.xz" "$1" &&
    echo "$ZIG_SHA256  $tmp/zig.tar.xz" | sha256sum -c --quiet -
}
fetch "$ZIG_URL" || fetch "$ZIG_MIRROR_URL" ||
  { echo "install-zig: neither mirror gave a file with sha256 $ZIG_SHA256" >&2; exit 1; }

mkdir -p "$dest"
tar -xJf "$tmp/zig.tar.xz" --strip-components=1 -C "$dest"
[ "$("$dest/zig" version)" = "$ZIG_VERSION" ] ||
  { echo "install-zig: expected Zig $ZIG_VERSION" >&2; exit 1; }
