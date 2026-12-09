#!/usr/bin/env bash
# aarch64 go/no-go: builds libghostty-vt (Zig, -Dcpu=baseline) on this machine
# and runs the tests that pin the carried Ghostty commits, then the workspace
# tests (display tests stay ignored). Prints the kernel page size: the tests
# run on whatever the machine has, so a 4 KiB kernel leaves 16K/64K untested.
# Usage: scripts/aarch64-gate.sh      (inside `nix develop`, on an aarch64 machine)
# Environment: GATE_ANY_ARCH=1 runs on another architecture (script self-test only).
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/.."

machine="$(uname -m)"
if [ "$machine" != aarch64 ] && [ "${GATE_ANY_ARCH:-0}" != 1 ]; then
  echo "aarch64-gate: this is $machine, not aarch64 (GATE_ANY_ARCH=1 overrides)" >&2
  exit 2
fi
page="$(getconf PAGESIZE)"
note="machine $machine, page size $page"
case "$page" in
  4096) note="$note: 16K/64K pages NOT tested" ;;
  16384 | 65536) note="$note: large-page kernel, covered" ;;
esac
echo "aarch64-gate: $note; zig $(zig version)"
if [ -n "${GITHUB_STEP_SUMMARY:-}" ]; then
  echo "aarch64 gate: $note" >>"$GITHUB_STEP_SUMMARY"
fi

step() {
  echo "== $*"
  "$@"
}

# The first cargo call builds libghostty-vt; every later one reuses it.
step cargo test -p tililix-vt --test abi_layout --test abi_source --no-fail-fast
step cargo test -p tililix-vt --test scrollback_compression --test scrollback_stored_cap \
  --test lazy_reflow --test lines --test terminfo_keys --test zig_cpu --no-fail-fast
step cargo test -p tililix-vt -- \
  clearing_the_scrollback_removes_placements_anchored_in_it \
  the_cursor_ends_below_an_image_taller_than_the_screen \
  a_huge_row_count_scrolls_no_more_than_the_tallest_image \
  an_unanswered_clipboard_read_gets_exactly_an_empty_osc52_answer \
  an_images_placeholder_cells_copy_as_blank_space \
  a_program_restoring_the_cursor_on_exit_keeps_the_default_blink
step cargo test -p tililix-term --test maintainer
step cargo test --workspace --no-fail-fast
echo "aarch64-gate: PASS ($note)"
