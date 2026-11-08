#!/usr/bin/env bash
# Tililix benchmarks on a private Xvfb display and a private session bus.
#
# Builds the instrumented binary (cargo feature `bench`) into target/bench, so
# the normal target/release binary never carries timestamp hooks. `--shipped`
# builds and drives the normal release binary instead (no bench feature). Like
# scripts/gtk-test.sh, this never touches the developer's display: it starts
# its own Xvfb, and only then passes --private-display to the runner, which
# refuses to start without it. dbus-run-session keeps the instance and its
# CLI clients off the session bus.
#
# Usage:
#   scripts/bench/bench.sh --smoke
#   scripts/bench/bench.sh [--runs N] [--scenarios flood,hog,flood-hog,idle,memory,throughput,adversary] [--out DIR]
#                          [--vtebench-benchmarks DIR] [--baseline DIR]
#   scripts/bench/bench.sh --shipped [--runs N] [--scenarios hog-probe,idle,memory] [--idle-panes 1,16] [--out DIR]
#   scripts/bench/bench.sh --weak [options]
set -euo pipefail

KIT="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ROOT="$(cd "$KIT/../.." && pwd)"
BIN="$ROOT/target/bench/release/tililix"

fail() {
  echo "bench: $1" >&2
  exit 2
}

PROFILE=normal
SHIPPED=0
IN_SCOPE=0
ARGS=()
for arg in "$@"; do
  case "$arg" in
    --weak) PROFILE=weak ;;
    --in-scope) IN_SCOPE=1 ;;
    --shipped) SHIPPED=1; ARGS+=("$arg") ;;
    *) ARGS+=("$arg") ;;
  esac
done
if [ "$SHIPPED" = 1 ]; then
  BIN="$ROOT/target/release/tililix"
fi

PY="$ROOT/.venv/bin/python"
[ -x "$PY" ] || PY="$(command -v python3)" || fail "python3 not found"
command -v Xvfb >/dev/null 2>&1 || fail "Xvfb not found (install: sudo pacman -S xorg-server-xvfb)"
command -v dbus-run-session >/dev/null 2>&1 || fail "dbus-run-session not found (install: sudo pacman -S dbus)"

if [ "$IN_SCOPE" = 0 ]; then
  # Zig 0.17.x; libghostty-vt's build.zig.zon requires 0.17.0.
  ZIG_DIR="${ZIG_DIR:-$HOME/.local/zig-x86_64-linux-0.17.1}"
  if [ -x "$ZIG_DIR/zig" ]; then
    export ZIG_PATH="$ZIG_DIR/zig"
    export PATH="$ZIG_DIR:$PATH"
  fi
  command -v zig >/dev/null 2>&1 || fail "zig not found. Set ZIG_DIR to your Zig 0.17 directory."
  if [ "$SHIPPED" = 1 ]; then
    (cd "$ROOT" && cargo build --release --quiet -p tililix-gtk)
  else
    (cd "$ROOT" && cargo build --release --quiet -p tililix-gtk --features bench --target-dir "$ROOT/target/bench")
  fi
fi
[ -x "$BIN" ] || fail "no binary at $BIN"

# --weak re-runs this script inside a user scope capped at 2 GiB and pinned
# to CPUs 0 and 1. Xvfb, Tililix, its children and the injector then all
# share two CPUs. taskset works on every scheduler; CPU quotas would not,
# because PDS ignores them. --in-scope marks the re-run (no rebuild, no
# second re-exec).
if [ "$PROFILE" = weak ] && [ "$IN_SCOPE" = 0 ]; then
  for tool in systemd-run taskset; do
    if ! command -v "$tool" >/dev/null 2>&1; then
      echo "bench: weak-machine profile skipped: $tool not found" >&2
      exit 0
    fi
  done
  if ! systemd-run --user --scope --quiet true >/dev/null 2>&1; then
    echo "bench: weak-machine profile skipped: systemd-run --user --scope does not work here" >&2
    exit 0
  fi
  exec systemd-run --user --scope --quiet -p MemoryMax=2G -- \
    taskset -c 0,1 "$KIT/bench.sh" --weak --in-scope "${ARGS[@]}"
fi

# Xvfb claims a free display itself and reports it on -displayfd, as in
# scripts/gtk-test.sh, so concurrent runs never share a screen.
DISPLAY_FILE="$(mktemp)"
XVFB_LOG="$(mktemp)"
Xvfb -displayfd 3 -screen 0 1280x800x24 -nolisten tcp 3>"$DISPLAY_FILE" >"$XVFB_LOG" 2>&1 &
XVFB_PID=$!
cleanup() {
  kill "$XVFB_PID" 2>/dev/null || true
  rm -f "$DISPLAY_FILE" "$XVFB_LOG"
}
trap cleanup EXIT

for _ in $(seq 1 50); do
  [ -s "$DISPLAY_FILE" ] && break
  sleep 0.1
done
DISPLAY_NUM="$(tr -d '[:space:]' <"$DISPLAY_FILE")"
if [ -z "$DISPLAY_NUM" ]; then
  tail -n 20 "$XVFB_LOG" >&2
  fail "Xvfb failed to start"
fi

export DISPLAY=":$DISPLAY_NUM"
export GDK_BACKEND=x11
unset WAYLAND_DISPLAY DBUS_SESSION_BUS_ADDRESS TILILIX_PANE
export PYTHONPATH="$KIT${PYTHONPATH:+:$PYTHONPATH}"

cd "$ROOT"
dbus-run-session -- "$PY" -m tililix_bench --private-display --binary "$BIN" --profile "$PROFILE" "${ARGS[@]}"
