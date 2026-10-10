#!/usr/bin/env bash
# GL wait bench: does the GTK main thread block in GL/GSK waits enough to build a render thread?
#
# Runs a bench build of Tililix ON YOUR CURRENT SESSION (a window opens), floods 4 panes and
# loads every CPU with stress-ng, once with GTK's default GSK renderer and once with
# GSK_RENDERER=ngl, then prints a verdict table. Raw data: bench-results/gl-wait/<time>/.
# Needs no root: it samples /proc and reads the build's own `paint` timings.
#
# Usage:
#   scripts/bench/gl-wait.sh [--duration S] [--yes]     # S: measured window per config, 5-60 (default 30)
#   scripts/bench/gl-wait.sh --private-display [...]    # dry run on a private Xvfb (llvmpipe), for development
set -euo pipefail

KIT="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ROOT="$(cd "$KIT/../.." && pwd)"
BIN="$ROOT/target/bench/release/tililix"
ZIG_DIR="${ZIG_DIR:-$HOME/.local/zig-x86_64-linux-0.16.0}"
BUILD_CMD="ZIG_PATH=$ZIG_DIR/zig PATH=$ZIG_DIR:\$PATH cargo build --release -p tililix-gtk --features bench --target-dir target/bench"

fail() {
  echo "gl-wait: $1" >&2
  exit 2
}

DURATION=30
ASSUME_YES=0
PRIVATE=0
PASS=()
while [ $# -gt 0 ]; do
  case "$1" in
    --duration) DURATION="${2:?--duration needs seconds}"; shift ;;
    --yes) ASSUME_YES=1 ;;
    --private-display) PRIVATE=1 ;;
    --configs) PASS+=(--configs "${2:?}"); shift ;;
    -h|--help) sed -n '2,13p' "$0"; exit 0 ;;
    *) fail "unknown option $1" ;;
  esac
  shift
done
case "$DURATION" in ''|*[!0-9]*) fail "--duration takes whole seconds" ;; esac
[ "$DURATION" -ge 5 ] && [ "$DURATION" -le 60 ] || fail "--duration must be 5-60 s"

PY="$ROOT/.venv/bin/python"
[ -x "$PY" ] || PY="$(command -v python3)" || fail "python3 not found"
command -v stress-ng >/dev/null 2>&1 || fail "stress-ng not found (install: sudo pacman -S stress-ng)"

# The bench build (release profile + `bench` feature), built only when missing.
if [ ! -x "$BIN" ]; then
  if [ -x "$ZIG_DIR/zig" ]; then
    echo "gl-wait: no bench build yet; building it (first build takes ~5 min):"
    echo "    (cd $ROOT && $BUILD_CMD)"
    (cd "$ROOT" && ZIG_PATH="$ZIG_DIR/zig" PATH="$ZIG_DIR:$PATH" \
      cargo build --release -p tililix-gtk --features bench --target-dir "$ROOT/target/bench")
  else
    fail "no bench build at $BIN and no Zig 0.16 at $ZIG_DIR. Build it with:
    (cd $ROOT && $BUILD_CMD)"
  fi
fi
if [ -n "$(find "$ROOT/crates" -name '*.rs' -newer "$BIN" -print -quit)" ]; then
  echo "gl-wait: warning: sources are newer than $BIN; rebuild with:"
  echo "    (cd $ROOT && $BUILD_CMD)"
fi

CONFIGS=2
for ((i = 0; i < ${#PASS[@]}; i++)); do
  [ "${PASS[$i]}" = --configs ] && CONFIGS=$(tr ',' '\n' <<<"${PASS[$((i + 1))]}" | grep -c .)
done
TOTAL=$(( CONFIGS * (DURATION + 12) ))
CPUS="$(nproc)"

if [ "$PRIVATE" = 0 ] && [ "$ASSUME_YES" = 0 ]; then
  cat <<EOF
This opens a Tililix window on your session, floods 4 panes with text and loads all
$CPUS CPUs with stress-ng, $CONFIGS times, for about $TOTAL s in total. Keep the window
visible and leave the machine alone meanwhile (a hidden window stops drawing).
Ctrl+C stops everything.
EOF
  read -r -p "Start? [y/N] " answer
  case "$answer" in y|Y|yes) ;; *) echo "gl-wait: cancelled"; exit 0 ;; esac
fi

# Defence in depth: the runner stops its processes itself; if it dies, this kills the process
# groups it recorded (Tililix with its panes, stress-ng).
PIDFILE="$(mktemp)"
XVFB_PID=
cleanup() {
  if [ -s "$PIDFILE" ]; then
    while read -r pgid; do
      [ -n "$pgid" ] && kill -KILL -- "-$pgid" 2>/dev/null || true
    done <"$PIDFILE"
  fi
  rm -f "$PIDFILE"
  [ -n "$XVFB_PID" ] && kill "$XVFB_PID" 2>/dev/null || true
}
trap cleanup EXIT
trap 'exit 130' INT TERM

export PYTHONPATH="$KIT${PYTHONPATH:+:$PYTHONPATH}"
unset TILILIX_PANE
RUNNER=("$PY" -m tililix_bench.gl_wait --binary "$BIN" --duration "$DURATION" --pidfile "$PIDFILE" "${PASS[@]}")

if [ "$PRIVATE" = 0 ]; then
  cd "$ROOT"
  "${RUNNER[@]}"
  exit $?
fi

# Dry run: a private Xvfb display and session bus, as scripts/bench/bench.sh does.
command -v Xvfb >/dev/null 2>&1 || fail "Xvfb not found (install: sudo pacman -S xorg-server-xvfb)"
command -v dbus-run-session >/dev/null 2>&1 || fail "dbus-run-session not found"
DISPLAY_FILE="$(mktemp)"
Xvfb -displayfd 3 -screen 0 1280x800x24 -nolisten tcp 3>"$DISPLAY_FILE" >/dev/null 2>&1 &
XVFB_PID=$!
for _ in $(seq 1 50); do
  [ -s "$DISPLAY_FILE" ] && break
  sleep 0.1
done
DISPLAY_NUM="$(tr -d '[:space:]' <"$DISPLAY_FILE")"
rm -f "$DISPLAY_FILE"
[ -n "$DISPLAY_NUM" ] || fail "Xvfb failed to start"
export DISPLAY=":$DISPLAY_NUM" GDK_BACKEND=x11
unset WAYLAND_DISPLAY DBUS_SESSION_BUS_ADDRESS
cd "$ROOT"
# The private bus's portal chatter goes to a file; the runner's report is on stdout.
BUS_LOG="$(mktemp)"
# Daemons it activates (gnome-keyring) print NAME=value lines on stdout: never show them.
set +e
dbus-run-session -- "${RUNNER[@]}" 2>"$BUS_LOG" | grep --line-buffered -v '^[A-Za-z_][A-Za-z0-9_]*='
status="${PIPESTATUS[0]}"
set -e
[ "$status" = 0 ] || tail -n 20 "$BUS_LOG" >&2
rm -f "$BUS_LOG"
exit "$status"
