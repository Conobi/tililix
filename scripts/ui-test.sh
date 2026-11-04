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
set -euo pipefail

# Pinned to English: the developer's locale must change neither Tililix's
# text nor GTK's, since the tests look widgets up by their English labels.
export LC_ALL=C.UTF-8
unset LANGUAGE

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
PYTEST="$ROOT/.venv/bin/pytest"
A11Y_CONF=/usr/share/defaults/at-spi2/accessibility.conf
REGISTRYD=/usr/lib/at-spi2-registryd

fail() {
  echo "ui-test: $1" >&2
  exit 2
}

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
trap 'rm -f "$XVFB_LOG"; [ -z "$STAGED" ] || rm -rf "$STAGED"' EXIT
export XVFB_LOG

# -d lets Xvfb claim a free display itself (-displayfd). The older -a guesses a
# number from lock files, then runs the command on that display even when its
# own Xvfb lost the race to a concurrent run, so two suites shared one screen.
rc=0
xvfb-run -d -e "$XVFB_LOG" dbus-run-session -- sh -c '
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
  "$PYTEST" "$@"
  rc=$?
  kill %1 2>/dev/null
  if [ $rc -ne 0 ]; then
    if command -v xdpyinfo >/dev/null 2>&1 && ! xdpyinfo >/dev/null 2>&1; then
      echo "ui-test: Xvfb exited." >&2
    fi
    echo "ui-test: last lines of the Xvfb log:" >&2
    tail -n 40 "$XVFB_LOG" | sed "s/^/      /" >&2
  fi
  exit $rc
' -- "$@" || rc=$?
exit $rc
