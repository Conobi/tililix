#!/usr/bin/env bash
# Runs the tests/ui pytest harness on a private Xvfb display.
#
# Like scripts/gtk-test.sh, this is the only supported way to run the UI tests:
# they drive a real Tililix window through AT-SPI, so run bare they would take
# over the developer's desktop session. TILILIX_TEST_DISPLAY=1 is exported here
# and nowhere else outside the wrappers.
#
# Arch's org.a11y.* service files rely on systemd activation (and
# at-spi-bus-launcher spawns dbus-broker, which also needs systemd), so a plain
# dbus-daemon serves the accessibility bus instead and both the app and pyatspi
# find it through AT_SPI_BUS_ADDRESS.
#
# Usage:
#   scripts/ui-test.sh                    # whole suite
#   scripts/ui-test.sh test_splits.py     # one file (bare filename, cwd is tests/ui)
#   scripts/ui-test.sh -k some_test       # any other pytest arguments
#   scripts/ui-test.sh --wm openbox [--compositor picom] [--gl glx|egl] test_tabs.py
#                                         # flags come first; the rest goes to pytest
#
# Every test is limited to UI_TEST_TIMEOUT seconds (default 120; pytest-timeout kills the
# whole run on the first that exceeds it and names it), and the whole run to
# UI_TEST_RUN_TIMEOUT seconds (default 3600; TERM, then KILL after 5 s). Both must be
# positive whole numbers. Ctrl-C or SIGTERM takes the Xvfb, the buses
# and every process under them down with the run.
set -euo pipefail

# Pinned to English: the developer's locale must change neither Tililix's
# text nor GTK's, since the tests look widgets up by their English labels.
export LC_ALL=C.UTF-8
unset LANGUAGE

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
TEST_TIMEOUT="${UI_TEST_TIMEOUT:-120}"
RUN_TIMEOUT="${UI_TEST_RUN_TIMEOUT:-3600}"
# The limits are this script's own settings: the app and the tests never see them.
unset UI_TEST_TIMEOUT UI_TEST_RUN_TIMEOUT
# Seconds a process group gets to leave on TERM before it is killed.
GRACE=5
PYTEST="$ROOT/.venv/bin/pytest"
A11Y_CONF=/usr/share/defaults/at-spi2/accessibility.conf
REGISTRYD=/usr/lib/at-spi2-registryd

fail() {
  echo "ui-test: $1" >&2
  exit 2
}

WM=""
COMP=""
GL_BACKEND=""
while [ $# -gt 0 ]; do
  case "$1" in
    --wm | --compositor | --gl)
      [ $# -ge 2 ] || fail "$1 needs a value"
      case "$1" in
        --wm) WM="$2" ;;
        --compositor) COMP="$2" ;;
        --gl) GL_BACKEND="$2" ;;
      esac
      shift 2
      ;;
    *) break ;;
  esac
done
# shellcheck source=lib/x11-wm.sh
. "$ROOT/scripts/lib/x11-wm.sh"
if [ -n "$COMP" ] && [ -z "$WM" ]; then WM=openbox; fi
x11_opts_validate "$WM" "$COMP" "$GL_BACKEND" || exit 2
x11_wm_check "$WM" "$COMP" || exit 2
export X11_WM="$WM" X11_COMP="$COMP" X11_WM_LIB="$ROOT/scripts/lib/x11-wm.sh"
if [ -n "$GL_BACKEND" ]; then export GDK_DEBUG="gl-$GL_BACKEND"; fi

[[ "$TEST_TIMEOUT" =~ ^[1-9][0-9]*$ ]] || fail "UI_TEST_TIMEOUT must be a whole number of seconds, got '$TEST_TIMEOUT'"
[[ "$RUN_TIMEOUT" =~ ^[1-9][0-9]*$ ]] || fail "UI_TEST_RUN_TIMEOUT must be a whole number of seconds, got '$RUN_TIMEOUT'"

[ -x "$PYTEST" ] || fail "no pytest in $ROOT/.venv — create it and install tests/ui/requirements.txt"
[ -f "$A11Y_CONF" ] || fail "missing $A11Y_CONF — install at-spi2-core"
[ -x "$REGISTRYD" ] || fail "missing $REGISTRYD — install at-spi2-core"
command -v xvfb-run >/dev/null 2>&1 || fail "xvfb-run not found (install xorg-server-xvfb)"
command -v dbus-run-session >/dev/null 2>&1 || fail "dbus-run-session not found (install dbus)"
command -v eglinfo >/dev/null 2>&1 || fail "eglinfo not found (install mesa-utils)"

export TILILIX_BIN="${TILILIX_BIN:-${CARGO_TARGET_DIR:-$ROOT/target}/release/tililix}"
[ -x "$TILILIX_BIN" ] || fail "no binary at $TILILIX_BIN — run: cargo build --release"

# A release binary reads catalogues only from an install (<exe dir>/../share/locale or the
# build prefix), never from its build directory. So a cargo-built binary runs from a private
# staged prefix: bin/tililix hard-linked to it, share/locale copied from the build's own
# $OUT_DIR/locale (which holds en@pseudo too once scripts/i18n/pseudo.py ran). A binary
# outside a cargo build directory runs as it is.
STAGED=""
BUILD_LOCALE="$(ls -dt "$(dirname "$TILILIX_BIN")"/build/tililix-gtk-*/out/locale 2>/dev/null | head -n 1 || true)"
if [ -n "$BUILD_LOCALE" ]; then
  STAGED="$(mktemp -d "$(dirname "$TILILIX_BIN")/ui-prefix.XXXXXX")"
  mkdir -p "$STAGED/bin" "$STAGED/share"
  ln "$TILILIX_BIN" "$STAGED/bin/tililix" 2>/dev/null || cp "$TILILIX_BIN" "$STAGED/bin/tililix"
  cp -R "$BUILD_LOCALE" "$STAGED/share/locale"
  export TILILIX_BIN="$STAGED/bin/tililix"
fi

export TILILIX_TEST_DISPLAY=1
# Mesa's software rasteriser: deterministic, and present wherever Mesa is.
export LIBGL_ALWAYS_SOFTWARE=1
export GDK_BACKEND=x11
export PYTEST

cd "$ROOT/tests/ui" || fail "no tests/ui directory"

# Xvfb's output goes to a log instead of /dev/null, so a display server dying
# mid-run leaves evidence. xvfb-run truncates that file when it cleans up, so
# the log is shown from inside, while the display still exists.
XVFB_LOG="$(mktemp)"
# `timeout` leads its own process group, so one signal reaches xvfb-run, the buses and pytest.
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
trap 'stop_run; rm -f "$XVFB_LOG"; [ -z "$STAGED" ] || rm -rf "$STAGED"' EXIT
trap 'echo "ui-test: interrupted." >&2; exit 130' INT
trap 'echo "ui-test: terminated." >&2; exit 143' TERM
export XVFB_LOG

# -d lets Xvfb claim a free display itself (-displayfd). The older -a guesses a
# number from lock files, then runs the command on that display even when its
# own Xvfb lost the race to a concurrent run, so two suites shared one screen.
rc=0
began=$SECONDS
timeout --kill-after="$GRACE" "$RUN_TIMEOUT" xvfb-run -d -e "$XVFB_LOG" dbus-run-session -- sh -c '
  # Tililix refuses to start without OpenGL: check this display has it.
  if ! eglinfo -B -p x11 2>/dev/null |
    grep -qE "OpenGL core profile version: (3\.[3-9]|[4-9]\.)|OpenGL ES profile version: OpenGL ES [3-9]\."; then
    echo "ui-test: no OpenGL 3.3 / GLES 3.0 on the private Xvfb (install mesa)" >&2
    exit 2
  fi
  ADDR_FILE=$(mktemp)
  dbus-daemon --config-file='"$A11Y_CONF"' --print-address=3 --fork 3>"$ADDR_FILE"
  AT_SPI_BUS_ADDRESS=$(cat "$ADDR_FILE")
  export AT_SPI_BUS_ADDRESS
  rm -f "$ADDR_FILE"
  '"$REGISTRYD"' &
  sleep 1.5
  . '"$X11_WM_LIB"'
  x11_wm_start "$X11_WM" "$X11_COMP" || exit 2
  "$PYTEST" --timeout='"$TEST_TIMEOUT"' --timeout-method=thread "$@"
  rc=$?
  kill %1 2>/dev/null
  x11_wm_stop
  if [ $rc -ne 0 ]; then
    if command -v xdpyinfo >/dev/null 2>&1 && ! xdpyinfo >/dev/null 2>&1; then
      echo "ui-test: Xvfb exited." >&2
    fi
    echo "ui-test: last lines of the Xvfb log:" >&2
    tail -n 40 "$XVFB_LOG" | sed "s/^/      /" >&2
  fi
  exit $rc
' -- "$@" &
RUN_PID=$!
wait "$RUN_PID" || rc=$?
RUN_PID=""
# `timeout` answers 124 when TERM was enough and 137 when it had to KILL after the grace
# period; a 137 before the limit passed was someone else's kill, not a timeout.
if [ "$rc" -eq 124 ] || { [ "$rc" -eq 137 ] && [ $((SECONDS - began)) -ge "$RUN_TIMEOUT" ]; }; then
  echo "ui-test: the run exceeded ${RUN_TIMEOUT}s and was killed." >&2
fi
exit $rc
