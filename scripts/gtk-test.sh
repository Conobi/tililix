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

# Pinned to English: the developer's locale must change neither Tililix's
# text nor GTK's, since the tests look widgets up by their English labels.
export LC_ALL=C.UTF-8
unset LANGUAGE

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
FILTER="${1:-}"

# Zig 0.16.x; libghostty-vt's build.zig.zon requires 0.16.0.
ZIG_DIR="${ZIG_DIR:-$HOME/.local/zig-x86_64-linux-0.16.0}"
if [ -x "$ZIG_DIR/zig" ]; then
  export ZIG_PATH="$ZIG_DIR/zig"
  export PATH="$ZIG_DIR:$PATH"
fi
command -v zig >/dev/null 2>&1 || {
  echo "gtk-test: zig not found. Set ZIG_DIR to your Zig 0.16 directory." >&2
  exit 2
}
command -v Xvfb >/dev/null 2>&1 || {
  echo "gtk-test: Xvfb not found (install xorg-server-xvfb)." >&2
  exit 2
}

# A private display, never the session's. Xvfb claims a free number itself and
# reports it on -displayfd, so a concurrent run cannot land on the same display
# (picking a number from lock files first could: the loser's Xvfb exited and
# its tests ran on the winner's screen).
# Its output is kept so that a display server dying mid-run (every later test
# then fails at once) leaves evidence.
DISPLAY_FILE="$(mktemp)"
XVFB_LOG="$(mktemp)"
Xvfb -displayfd 3 -screen 0 1280x800x24 -nolisten tcp 3>"$DISPLAY_FILE" >"$XVFB_LOG" 2>&1 &
XVFB_PID=$!
cleanup() {
  kill "$XVFB_PID" 2>/dev/null || true
  rm -f "$DISPLAY_FILE" "$XVFB_LOG"
}
trap cleanup EXIT

# Prints whether Xvfb is gone and the end of its log; called on failure.
xvfb_report() {
  if ! kill -0 "$XVFB_PID" 2>/dev/null; then
    local status=0
    wait "$XVFB_PID" 2>/dev/null || status=$?
    echo "gtk-test: Xvfb exited (status $status)." >&2
  fi
  echo "gtk-test: last lines of the Xvfb log:" >&2
  tail -n 40 "$XVFB_LOG" | sed 's/^/      /' >&2
}

for _ in $(seq 1 50); do
  [ -s "$DISPLAY_FILE" ] && break
  sleep 0.1
done
DISPLAY_NUM="$(tr -d '[:space:]' <"$DISPLAY_FILE")"
[ -n "$DISPLAY_NUM" ] || {
  echo "gtk-test: Xvfb failed to start." >&2
  xvfb_report
  exit 2
}

export DISPLAY=":$DISPLAY_NUM"
export GDK_BACKEND=x11
export TILILIX_TEST_DISPLAY=1
# Mesa's software rasteriser: deterministic, and present wherever Mesa is.
export LIBGL_ALWAYS_SOFTWARE=1

cd "$ROOT"

# Build once, outside the per-test loop, so failures below are test failures.
cargo test -p tililix-gtk --lib --bins --no-run --quiet

# Tililix refuses to start without OpenGL, so every display test needs GL on
# this Xvfb. Check it once, before any test runs.
GL_LOG="$(mktemp)"
if ! cargo test -p tililix-gtk --bins --quiet -- --ignored --exact --test-threads=1 \
  gl_context::tests::xvfb_has_gl >"$GL_LOG" 2>&1; then
  echo "gtk-test: no OpenGL 3.3 / GLES 3.0 on the private Xvfb (install mesa)" >&2
  sed -n '1,30p' "$GL_LOG" | sed 's/^/      /' >&2
  rm -f "$GL_LOG"
  exit 2
fi
rm -f "$GL_LOG"

# Discover the ignored tests per target: --list prints "path::to::name: test".
declare -a TARGETS=(--lib --bins)
declare -a RUN_TARGET=()
declare -a RUN_NAME=()
for target in "${TARGETS[@]}"; do
  while read -r name; do
    [ -n "$name" ] || continue
    # The D-Bus tests need a private bus, and the system rtkit test is
    # opt-in: scripts/bus-test.sh runs them.
    [[ "$name" == *bus_tests::* || "$name" == *system_rtkit* ]] && continue
    # Already run above, before every other test.
    [[ "$name" == gl_context::tests::xvfb_has_gl ]] && continue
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
    kill -0 "$XVFB_PID" 2>/dev/null || echo "      (Xvfb is no longer running)"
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
  xvfb_report
  exit 1
fi
