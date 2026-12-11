#!/usr/bin/env bash
# Runs inside demo-video.sh's private D-Bus session: starts Tililix, builds the scene, then runs
# $DEMO_STAGE. Not for direct use: it expects the scratch display and environment.
set -euo pipefail
# shellcheck source=scripts/demo/lib.sh
. "$DEMO_DIR/lib.sh"

if [ "$DEMO_STAGE" = screenshots ]; then
  # shellcheck source=scripts/demo/shots.sh
  . "$DEMO_DIR/shots.sh"
  shots_main
  exit 0
fi

# Panes start in `/`: their prompts show `/` then `/tmp`, never the scratch HOME's path.
cd /
# Synthetic loopback traffic with a slow swell, for btop's net graph; ends with the session.
python3 -I - >/dev/null 2>&1 <<'PY' &
import math, socket, threading, time
srv = socket.socket(); srv.bind(("127.0.0.1", 0)); srv.listen(1)
def sink():
    conn, _ = srv.accept()
    while conn.recv(1 << 20):
        pass
threading.Thread(target=sink, daemon=True).start()
cli = socket.create_connection(srv.getsockname())
t0 = time.time()
while time.time() - t0 < 120:
    rate = 3e6 * (1.2 + math.sin((time.time() - t0) * 1.3))   # bytes/s
    cli.sendall(b"x" * int(rate / 20))
    time.sleep(0.05)
PY
TRAFFIC_PID=$!
"$TILILIX_BIN" --profile Tililix >"$DEMO_TMP/tililix.log" 2>&1 &
APP_PID=$!
trap 'kill "$APP_PID" "$TRAFFIC_PID" 2>/dev/null || true' EXIT

wait_for_window
case "$DEMO_STAGE" in record|shot) capture_mask ;; esac
build_scene
assert_on_gpu "$APP_PID"
case "$DEMO_STAGE" in measure) ;; *) colour_scene ;; esac
case "$DEMO_STAGE" in
  shot) shoot scene ;;
  calibrate) calibrate ;;
  measure) record_start 60; sleep 8; record_stop ;;
  record) record_start 30; timeline; record_stop ;;
esac
