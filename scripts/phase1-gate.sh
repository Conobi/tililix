#!/usr/bin/env bash
set -euo pipefail

# Phase 1 verification gate — Terminal Core.
# All checks must pass for Phase 1 to be considered complete.
#
# Requires:
#   - Zig 0.15.2 on PATH (for libghostty-vt build)
#   - Rust stable toolchain
#   - GTK4 / libadwaita / pango / cairo system libraries

echo "=== Phase 1 Gate ==="
echo ""

echo "--- Unit tests: tililix-vt ---"
cargo test -p tililix-vt
echo ""

echo "--- Unit tests: tililix-pty ---"
cargo test -p tililix-pty
echo ""

echo "--- Unit tests: tililix-gtk (url_detector) ---"
cargo test -p tililix-gtk -- url_detector
echo ""

echo "--- Lint: clippy ---"
cargo clippy --workspace -- -D warnings
echo ""

echo "--- Lint: rustfmt ---"
cargo fmt --all --check
echo ""

echo "--- Benchmark: VT parse throughput ---"
cargo bench -p tililix-vt 2>&1
echo ""

echo "--- Benchmark: render frame time ---"
cargo bench -p tililix-gtk 2>&1
echo ""

echo ""
echo "=== Phase 1 Gate: ALL CHECKS PASSED ==="
