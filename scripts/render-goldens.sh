#!/usr/bin/env bash
# Rewrites the renderer's golden PNGs on llvmpipe. Run only when a change of the images is
# intended, then look at every changed PNG before committing it.
# Usage: scripts/render-goldens.sh [test-name-filter]
set -euo pipefail

root="$(cd "$(dirname "$0")/.." && pwd)"
export TILILIX_UPDATE_GOLDENS=1
export LIBGL_ALWAYS_SOFTWARE=1
export mesa_glthread=false

cargo test --manifest-path "$root/Cargo.toml" -p tililix-render --features test-egl \
  -- --test-threads=1 ${1:+"$1"}
git -C "$root" status --short -- crates/tililix-render/tests/goldens
