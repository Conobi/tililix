#!/usr/bin/env bash
# Builds the podman image tililix-build-<target> from its Containerfile, passing the
# Zig pin of this machine's architecture from packaging/zig.env. Skips an image whose inputs are unchanged unless
# REBUILD_IMAGES=1.
# Usage: build-image.sh <debian-13|fedora-43|arch>
set -euo pipefail

target="${1:?usage: build-image.sh <debian-13|fedora-43|arch>}"
here="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
containerfile="$here/containers/$target.Containerfile"
[ -f "$containerfile" ] || { echo "build-image: no $containerfile" >&2; exit 1; }
image="tililix-build-$target"

# The image carries a hash of everything it is built from; a changed
# Containerfile, Zig pin or Zig installer rebuilds it.
inputs="$(cat "$containerfile" "$here/zig.env" "$here/containers/install-zig.sh" "$here/containers/install-rustup.sh" | sha256sum | cut -d' ' -f1)"
current="$(podman image inspect --format '{{index .Labels "tililix.inputs"}}' "$image" 2>/dev/null || true)"
if [ "${REBUILD_IMAGES:-0}" != 1 ] && [ "$current" = "$inputs" ]; then
  echo "build-image: $image is up to date (REBUILD_IMAGES=1 rebuilds)"
  exit 0
fi
# shellcheck source=packaging/build/common.sh
source "$here/build/common.sh"
load_zig_pin
podman build --label "tililix.inputs=$inputs" \
  --build-arg "ZIG_VERSION=$ZIG_VERSION" --build-arg "ZIG_SHA256=$ZIG_SHA256" \
  --build-arg "ZIG_URL=$ZIG_URL" --build-arg "ZIG_MIRROR_URL=$ZIG_MIRROR_URL" \
  -f "$containerfile" -t "$image" "$here"
