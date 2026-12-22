#!/usr/bin/env bash
# Installs the pinned Rust toolchain into a build image through rustup-init, whose
# sha256 is pinned per architecture (the machine's `uname -m`).
# Environment: RUST_VERSION RUSTUP_VERSION RUSTUP_SHA256_X86_64 RUSTUP_SHA256_AARCH64
# (ARGs of the Containerfiles); RUSTUP_HOME and CARGO_HOME come from their ENV.
# Usage: install-rustup.sh [--print]   (--print shows "<triple> <sha256>" and exits)
set -euo pipefail

: "${RUST_VERSION:?}" "${RUSTUP_VERSION:?}" "${RUSTUP_SHA256_X86_64:?}" "${RUSTUP_SHA256_AARCH64:?}"
case "$(uname -m)" in
  x86_64) triple=x86_64-unknown-linux-gnu sha="$RUSTUP_SHA256_X86_64" ;;
  aarch64 | arm64) triple=aarch64-unknown-linux-gnu sha="$RUSTUP_SHA256_AARCH64" ;;
  *) echo "install-rustup: unsupported machine $(uname -m)" >&2; exit 1 ;;
esac
if [ "${1:-}" = --print ]; then
  echo "$triple $sha"
  exit 0
fi

tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
curl -fsSL --retry 3 -o "$tmp/rustup-init" \
  "https://static.rust-lang.org/rustup/archive/${RUSTUP_VERSION}/${triple}/rustup-init"
echo "$sha  $tmp/rustup-init" | sha256sum -c -
chmod +x "$tmp/rustup-init"
"$tmp/rustup-init" -y --no-modify-path --profile minimal --default-toolchain "$RUST_VERSION" \
  --component llvm-tools # llvm-profdata, for scripts/pgo.sh
