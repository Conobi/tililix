#!/usr/bin/env bash
# Grid flood bench: does reading the cell grid slow a flooded pane down?
#
# Runs a bench build of Tililix with one pane flooded by `seq 1000000` (repeated), alternating
# a shader that reads the cell grid, the same shader minus the grid read, and that baseline
# again as a control (its ratio to the baseline is the run-to-run noise), and prints the
# medians and the verdict: frame CPU p95 and median terminal-lock hold with the grid at most
# 1.10 x without. Raw data: bench-results/grid-flood/<time>/.
#
# Usage:
#   scripts/bench/grid-flood.sh [--runs N] [--repeat N] [--yes]   # your session: a window opens
#   scripts/bench/grid-flood.sh --private-display [--runs N]       # a private Xvfb (llvmpipe)
set -euo pipefail

KIT="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ROOT="$(cd "$KIT/../.." && pwd)"
BIN="$ROOT/target/bench/release/tililix"
ZIG_DIR="${ZIG_DIR:-$HOME/.local/zig-x86_64-linux-0.17.1}"

fail() {
  echo "grid-flood: $1" >&2
  exit 2
}

RUNS=3
REPEAT=20
ASSUME_YES=0
PRIVATE=0
while [ $# -gt 0 ]; do
  case "$1" in
    --runs) RUNS="${2:?--runs needs a count}"; shift ;;
    --repeat) REPEAT="${2:?--repeat needs a count}"; shift ;;
    --yes) ASSUME_YES=1 ;;
    --private-display) PRIVATE=1 ;;
    -h|--help) sed -n '2,12p' "$0"; exit 0 ;;
    *) fail "unknown option $1" ;;
  esac
  shift
done
case "$RUNS" in [1-5]) ;; *) fail "--runs must be 1-5" ;; esac
case "$REPEAT" in ''|*[!0-9]*) fail "--repeat must be 1-50" ;; esac
[ "$REPEAT" -ge 1 ] && [ "$REPEAT" -le 50 ] || fail "--repeat must be 1-50"

PY="$ROOT/.venv/bin/python"
[ -x "$PY" ] || PY="$(command -v python3)" || fail "python3 not found"

if [ ! -x "$BIN" ]; then
  [ -x "$ZIG_DIR/zig" ] || fail "no bench build at $BIN and no Zig 0.17 at $ZIG_DIR"
  echo "grid-flood: no bench build yet; building it (the first build takes ~5 min)"
  (cd "$ROOT" && ZIG_PATH="$ZIG_DIR/zig" PATH="$ZIG_DIR:$PATH" \
    cargo build --release -p tililix-gtk --features bench --target-dir "$ROOT/target/bench")
fi
if [ -n "$(find "$ROOT/crates" -name '*.rs' -newer "$BIN" -print -quit)" ]; then
  echo "grid-flood: warning: sources are newer than $BIN; rebuild it"
fi

if [ "$PRIVATE" = 0 ] && [ "$ASSUME_YES" = 0 ]; then
  cat <<EOF
This opens a Tililix window on your session $((RUNS * 3)) times, each flooding one pane for
about 20 s (about $((RUNS * 3 * 25)) s in total). Keep each window visible and leave the
machine alone meanwhile. Ctrl+C stops everything.
EOF
  read -r -p "Start? [y/N] " answer
  case "$answer" in y|Y|yes) ;; *) echo "grid-flood: cancelled"; exit 0 ;; esac
fi

# Defence in depth: the runner stops Tililix itself; if it dies, this kills the process group it recorded.
PIDFILE="$(mktemp)"
cleanup() {
  if [ -s "$PIDFILE" ]; then
    while read -r pgid; do
      [ -n "$pgid" ] && kill -KILL -- "-$pgid" 2>/dev/null || true
    done <"$PIDFILE"
  fi
  rm -f "$PIDFILE"
  [ -n "${XVFB_PID:-}" ] && kill "$XVFB_PID" 2>/dev/null || true
}
trap cleanup EXIT
trap 'exit 130' INT TERM

export PYTHONPATH="$KIT${PYTHONPATH:+:$PYTHONPATH}"
unset TILILIX_PANE
RUNNER=("$PY" -m tililix_bench.grid_flood --binary "$BIN" --runs "$RUNS" --repeat "$REPEAT" --pidfile "$PIDFILE")

if [ "$PRIVATE" = 0 ]; then
  cd "$ROOT"
  set +e
  "${RUNNER[@]}"
  status=$?
  set -e
  exit "$status"
fi

command -v Xvfb >/dev/null 2>&1 || fail "Xvfb not found (install: sudo pacman -S xorg-server-xvfb)"
command -v dbus-run-session >/dev/null 2>&1 || fail "dbus-run-session not found"
command -v xdotool >/dev/null 2>&1 || fail "xdotool not found"
# Xvfb picks a free display and writes its number on fd 1; `read -t` bounds the wait.
coproc XVFB { exec Xvfb -displayfd 1 -screen 0 1280x800x24 -nolisten tcp 2>/dev/null; }
read -r -t 10 DISPLAY_NUM <&"${XVFB[0]}" || fail "Xvfb failed to start"
export DISPLAY=":$DISPLAY_NUM" GDK_BACKEND=x11
unset WAYLAND_DISPLAY DBUS_SESSION_BUS_ADDRESS
cd "$ROOT"
BUS_LOG="$(mktemp)"
# Daemons the private bus activates print NAME=value lines on stdout: never show them.
set +e
dbus-run-session -- "${RUNNER[@]}" --private-display 2>"$BUS_LOG" | grep --line-buffered -v '^[A-Za-z_][A-Za-z0-9_]*='
status="${PIPESTATUS[0]}"
set -e
[ "$status" -le 1 ] || tail -n 20 "$BUS_LOG" >&2
rm -f "$BUS_LOG"
exit "$status"
