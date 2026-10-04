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
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
FILTER="${1:-bus_tests::}"

ZIG_DIR="${ZIG_DIR:-$HOME/.local/zig-x86_64-linux-0.16.0}"
if [ -x "$ZIG_DIR/zig" ]; then
  export ZIG_PATH="$ZIG_DIR/zig"
  export PATH="$ZIG_DIR:$PATH"
fi
command -v zig >/dev/null 2>&1 || {
  echo "bus-test: zig not found. Set ZIG_DIR to your Zig 0.16 directory." >&2
  exit 2
}
command -v dbus-run-session >/dev/null 2>&1 || {
  echo "bus-test: dbus-run-session not found (install dbus)." >&2
  exit 2
}

cd "$ROOT"
# Build outside the private bus, so failures below are test failures.
cargo test -p tililix-gtk --bins --no-run --quiet

export TILILIX_TEST_BUS=1
exec dbus-run-session -- cargo test -p tililix-gtk --bins --quiet -- \
  --ignored --test-threads=1 "$FILTER"
