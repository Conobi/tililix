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

export TILILIX_BIN="${TILILIX_BIN:-$ROOT/target/release/tililix}"
[ -x "$TILILIX_BIN" ] || fail "no binary at $TILILIX_BIN — run: cargo build --release"

export TILILIX_TEST_DISPLAY=1
export GDK_BACKEND=x11
export PYTEST

cd "$ROOT/tests/ui" || fail "no tests/ui directory"

# -d lets Xvfb claim a free display itself (-displayfd). The older -a guesses a
# number from lock files, then runs the command on that display even when its
# own Xvfb lost the race to a concurrent run, so two suites shared one screen.
exec xvfb-run -d dbus-run-session -- sh -c '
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
  exit $rc
' -- "$@"
