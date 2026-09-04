#!/usr/bin/env bash
# Runs the display-gated Rust tests of tililix-gtk on a private Xvfb display.
#
# These tests are #[ignore]d and refuse to run without TILILIX_TEST_DISPLAY=1,
# which only this script and scripts/ui-test.sh export — and only after they
# have created a display of their own. That is deliberate: run bare, they used
# to inherit the developer's DISPLAY and open real windows on their desktop.
#
# gtk4::init() binds GTK to the calling thread and cannot be undone, so the
# tests cannot share a process: every test is run alone, in its own cargo
# invocation, by exact name. Names are discovered from the binaries rather than
# hardcoded, so a new #[ignore]d test is picked up automatically.
#
# Usage:
#   scripts/gtk-test.sh            # every display-gated test
#   scripts/gtk-test.sh <filter>   # only tests whose name contains <filter>
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
FILTER="${1:-}"

# Zig 0.15.2 exactly; 0.16+ breaks libghostty-vt's build.
ZIG_DIR="${ZIG_DIR:-$HOME/.local/zig-x86_64-linux-0.15.2}"
if [ -x "$ZIG_DIR/zig" ]; then
  export ZIG_PATH="$ZIG_DIR/zig"
  export PATH="$ZIG_DIR:$PATH"
fi
command -v zig >/dev/null 2>&1 || {
  echo "gtk-test: zig not found. Set ZIG_DIR to your Zig 0.15.2 directory." >&2
  exit 2
}
command -v Xvfb >/dev/null 2>&1 || {
  echo "gtk-test: Xvfb not found (install xorg-server-xvfb)." >&2
  exit 2
}

# A private display, never the session's. Search from :90 upwards for a number
# with no X socket and no lock file, then hold it for the whole run.
pick_display() {
  local n
  for n in $(seq 90 119); do
    if [ ! -e "/tmp/.X11-unix/X$n" ] && [ ! -e "/tmp/.X$n-lock" ]; then
      echo "$n"
      return 0
    fi
  done
  return 1
}

DISPLAY_NUM="$(pick_display)" || {
  echo "gtk-test: no free display number in :90-:119." >&2
  exit 2
}

Xvfb ":$DISPLAY_NUM" -screen 0 1280x800x24 -nolisten tcp >/dev/null 2>&1 &
XVFB_PID=$!
cleanup() { kill "$XVFB_PID" 2>/dev/null || true; }
trap cleanup EXIT

for _ in $(seq 1 50); do
  [ -e "/tmp/.X11-unix/X$DISPLAY_NUM" ] && break
  sleep 0.1
done
[ -e "/tmp/.X11-unix/X$DISPLAY_NUM" ] || {
  echo "gtk-test: Xvfb failed to start on :$DISPLAY_NUM." >&2
  exit 2
}

export DISPLAY=":$DISPLAY_NUM"
export GDK_BACKEND=x11
export TILILIX_TEST_DISPLAY=1

cd "$ROOT"

# Build once, outside the per-test loop, so failures below are test failures.
cargo test -p tililix-gtk --lib --bins --no-run --quiet

# Discover the ignored tests per target: --list prints "path::to::name: test".
declare -a TARGETS=(--lib --bins)
declare -a RUN_TARGET=()
declare -a RUN_NAME=()
for target in "${TARGETS[@]}"; do
  while read -r name; do
    [ -n "$name" ] || continue
    if [ -n "$FILTER" ] && [[ "$name" != *"$FILTER"* ]]; then
      continue
    fi
    RUN_TARGET+=("$target")
    RUN_NAME+=("$name")
  done < <(cargo test -p tililix-gtk "$target" --quiet -- --ignored --list 2>/dev/null |
    sed -n 's/^\(.*\): test$/\1/p')
done

total=${#RUN_NAME[@]}
if [ "$total" -eq 0 ]; then
  echo "gtk-test: no display-gated tests matched${FILTER:+ filter '$FILTER'}." >&2
  exit 1
fi

LOG_DIR="$(mktemp -d)"
trap 'cleanup; rm -rf "$LOG_DIR"' EXIT

failed=()
for i in $(seq 0 $((total - 1))); do
  target="${RUN_TARGET[$i]}"
  name="${RUN_NAME[$i]}"
  log="$LOG_DIR/$i.log"
  printf '  [%d/%d] %s %s ... ' "$((i + 1))" "$total" "$target" "$name"
  if cargo test -p tililix-gtk "$target" --quiet -- \
    --ignored --exact --test-threads=1 "$name" >"$log" 2>&1; then
    echo ok
  else
    echo FAILED
    sed -n '1,40p' "$log" | sed 's/^/      /'
    failed+=("cargo test -p tililix-gtk $target -- --ignored --exact $name")
  fi
done

echo
echo "gtk-test: $((total - ${#failed[@]}))/$total passed on DISPLAY=$DISPLAY"
if [ ${#failed[@]} -gt 0 ]; then
  echo "failed:"
  for f in "${failed[@]}"; do
    echo "  $f"
  done
  echo "(re-run any of the above under this script's environment)"
  exit 1
fi
