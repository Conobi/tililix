#!/usr/bin/env bash
# Runs the D-Bus tests of tililix-gtk on a private session bus.
#
# They are #[ignore]d and refuse to run without TILILIX_TEST_BUS=1, which only
# this script exports, inside dbus-run-session. Run bare, they would talk to the
# developer's own notification server and post real notifications.
#
# Usage:
#   scripts/bus-test.sh            # every D-Bus test
#   scripts/bus-test.sh <filter>   # only tests whose name contains <filter>
#
# The tests run in one process, so the limit is on the whole run: BUS_TEST_TIMEOUT seconds
# (default 600, a positive whole number). A run that exceeds it gets TERM, then KILL after
# 5 s, with its bus, and is reported as a failure.
# Ctrl-C or SIGTERM takes the bus and the tests down with the run.
set -euo pipefail

# Pinned to English: the developer's locale must change neither Tililix's
# text nor GTK's, since the tests look widgets up by their English labels.
export LC_ALL=C.UTF-8
unset LANGUAGE

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
FILTER="${1:-bus_tests::}"
RUN_TIMEOUT="${BUS_TEST_TIMEOUT:-600}"
# The limit is this script's own setting: the tests never see it.
unset BUS_TEST_TIMEOUT
[[ "$RUN_TIMEOUT" =~ ^[1-9][0-9]*$ ]] || {
  echo "bus-test: BUS_TEST_TIMEOUT must be a whole number of seconds, got '$RUN_TIMEOUT'." >&2
  exit 2
}
# Seconds a process group gets to leave on TERM before it is killed.
GRACE=5

ZIG_DIR="${ZIG_DIR:-$HOME/.local/zig-$(uname -m)-linux-0.17.1}"
if [ -x "$ZIG_DIR/zig" ]; then
  export ZIG_PATH="$ZIG_DIR/zig"
  export PATH="$ZIG_DIR:$PATH"
fi
command -v zig >/dev/null 2>&1 || {
  echo "bus-test: zig not found. Set ZIG_DIR to your Zig 0.17 directory." >&2
  exit 2
}
command -v dbus-run-session >/dev/null 2>&1 || {
  echo "bus-test: dbus-run-session not found (install dbus)." >&2
  exit 2
}

cd "$ROOT"
# Build outside the private bus, so failures below are test failures.
cargo test -p tililix-gtk --bins --no-run --quiet
TEST_BIN="$(cargo test -p tililix-gtk --bins --no-run --message-format=json 2>/dev/null |
  python3 -c 'import json, sys
for line in sys.stdin:
    m = json.loads(line)
    if m.get("reason") == "compiler-artifact" and m.get("profile", {}).get("test") and m.get("executable"):
        print(m["executable"])')"
[ -x "$TEST_BIN" ] || {
  echo "bus-test: cannot find the test binary." >&2
  exit 2
}

# The private bus activates nothing but a fake notification daemon (the
# activatable_daemon test, run by the same binary). No system service file
# is visible, so no real service can start on it.
WORK="$(mktemp -d)"
# `timeout` leads its own process group, so one signal reaches the bus and the tests.
RUN_PID=""
stop_run() {
  [ -n "$RUN_PID" ] || return 0
  kill -TERM -- "-$RUN_PID" 2>/dev/null || true
  # Returns as soon as the leader is gone, at the latest after GRACE seconds.
  timeout "$GRACE" tail --pid="$RUN_PID" -f /dev/null 2>/dev/null || true
  kill -KILL -- "-$RUN_PID" 2>/dev/null || true
  wait "$RUN_PID" 2>/dev/null || true
  RUN_PID=""
}
trap 'stop_run; rm -rf "$WORK"' EXIT
trap 'echo "bus-test: interrupted." >&2; exit 130' INT
trap 'echo "bus-test: terminated." >&2; exit 143' TERM
mkdir "$WORK/services"
cat >"$WORK/services/org.freedesktop.Notifications.service" <<EOF2
[D-BUS Service]
Name=org.freedesktop.Notifications
Exec=/usr/bin/env TILILIX_FAKE_NOTIFY_DAEMON=1 "$TEST_BIN" --ignored --exact desktop_notify::fdo::tests::bus_tests::activatable_daemon --test-threads=1 --quiet
EOF2
cat >"$WORK/bus.conf" <<EOF2
<!DOCTYPE busconfig PUBLIC "-//freedesktop//DTD D-Bus Bus Configuration 1.0//EN"
 "http://www.freedesktop.org/standards/dbus/1.0/busconfig.dtd">
<busconfig>
  <type>session</type>
  <listen>unix:dir=$WORK</listen>
  <auth>EXTERNAL</auth>
  <servicedir>$WORK/services</servicedir>
  <policy context="default">
    <allow send_destination="*" eavesdrop="true"/>
    <allow eavesdrop="true"/>
    <allow own="*"/>
  </policy>
</busconfig>
EOF2

export TILILIX_TEST_BUS=1
# The bus daemon and what it activates must not learn the real session bus.
unset DBUS_SESSION_BUS_ADDRESS
rc=0
began=$SECONDS
timeout --kill-after="$GRACE" "$RUN_TIMEOUT" \
  dbus-run-session --config-file="$WORK/bus.conf" -- cargo test -p tililix-gtk --bins --quiet -- \
  --ignored --test-threads=1 "$FILTER" &
RUN_PID=$!
wait "$RUN_PID" || rc=$?
RUN_PID=""
# `timeout` answers 124 when TERM was enough and 137 when it had to KILL after the grace
# period; a 137 before the limit passed was someone else's kill, not a timeout.
if [ "$rc" -eq 124 ] || { [ "$rc" -eq 137 ] && [ $((SECONDS - began)) -ge "$RUN_TIMEOUT" ]; }; then
  echo "bus-test: the run exceeded ${RUN_TIMEOUT}s and was killed." >&2
fi
exit "$rc"
