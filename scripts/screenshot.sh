#!/usr/bin/env bash
# Captures a screenshot of Tililix running on a private Xvfb display.
#
# Same rule as scripts/gtk-test.sh and scripts/ui-test.sh: never the
# developer's session. This one exists for the chrome/CSS work, where the only
# way to judge a fix is to look at it — it launches the release binary on a
# display of its own, optionally drives it with xdotool, and writes a PNG.
#
# Usage:
#   scripts/screenshot.sh out.png                   # bare window
#   scripts/screenshot.sh out.png 'key ctrl+shift+t' 'key ctrl+shift+t'
#     ...each extra argument is passed to xdotool once the window is up.
#
# Environment:
#   TILILIX_BIN   binary to run (default target/release/tililix)
#   SETTLE        seconds to wait after each xdotool command (default 0.6)
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
OUT="${1:?usage: screenshot.sh <out.png> [xdotool-command ...]}"
shift || true
SETTLE="${SETTLE:-0.6}"
BIN="${TILILIX_BIN:-$ROOT/target/release/tililix}"

[ -x "$BIN" ] || { echo "screenshot: no binary at $BIN — run: cargo build --release" >&2; exit 2; }
for tool in Xvfb xdotool import dbus-run-session; do
  command -v "$tool" >/dev/null 2>&1 || { echo "screenshot: $tool not found" >&2; exit 2; }
done

pick_display() {
  local n
  for n in $(seq 90 119); do
    if [ ! -e "/tmp/.X11-unix/X$n" ] && [ ! -e "/tmp/.X$n-lock" ]; then
      echo "$n"; return 0
    fi
  done
  return 1
}
DISPLAY_NUM="$(pick_display)" || { echo "screenshot: no free display in :90-:119." >&2; exit 2; }

Xvfb ":$DISPLAY_NUM" -screen 0 1280x800x24 -nolisten tcp >/dev/null 2>&1 &
XVFB_PID=$!
APP_PID=""
cleanup() {
  [ -n "$APP_PID" ] && kill "$APP_PID" 2>/dev/null || true
  kill "$XVFB_PID" 2>/dev/null || true
}
trap cleanup EXIT

export DISPLAY=":$DISPLAY_NUM"
export GDK_BACKEND=x11
for _ in $(seq 1 50); do
  [ -e "/tmp/.X11-unix/X$DISPLAY_NUM" ] && break
  sleep 0.1
done

# A private session bus, not the developer's. Tililix is a single-instance
# GApplication: on the shared bus a second launch hands its command line to the
# already-running instance and exits, which both leaves this display empty and
# opens a window on the developer's real desktop.
dbus-run-session -- "$BIN" >"${TILILIX_LOG:-/dev/null}" 2>&1 &
APP_PID=$!

# Wait for a mapped window rather than sleeping blind.
for _ in $(seq 1 100); do
  if xdotool search --onlyvisible --class -- tililix >/dev/null 2>&1; then break; fi
  sleep 0.1
done
sleep 1

for cmd in "$@"; do
  # shellcheck disable=SC2086
  xdotool $cmd
  sleep "$SETTLE"
done

import -window root "$OUT"
echo "screenshot: wrote $OUT on DISPLAY=:$DISPLAY_NUM"
