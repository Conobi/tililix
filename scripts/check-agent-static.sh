#!/bin/sh
# Builds the host agent and checks it is what the Flatpak needs: static (runs on
# any host libc, NixOS and Alpine included), within the size budget, and
# answering --version. Exits 1 with the reason on the first failure.
#
#   scripts/check-agent-static.sh
#   TILILIX_AGENT_BUDGET=2000000 scripts/check-agent-static.sh
set -eu

root=$(cd "$(dirname "$0")/.." && pwd)
budget=${TILILIX_AGENT_BUDGET:-1048576}
fail() { echo "check-agent-static: $*" >&2; exit 1; }

command -v readelf >/dev/null 2>&1 || fail "readelf (binutils) is required"
bin=$("$root/scripts/build-agent.sh")
[ -x "$bin" ] || fail "no binary at $bin"

size=$(wc -c <"$bin")
[ "$size" -le "$budget" ] || fail "$bin is $size bytes, over the $budget byte budget"

if readelf -lW "$bin" | grep -q INTERP; then
  fail "$bin asks for a dynamic loader"
fi
if readelf -dW "$bin" 2>/dev/null | grep -q NEEDED; then
  fail "$bin has shared library dependencies"
fi

version=$("$bin" --version) || fail "$bin --version failed"
case "$version" in
  "tililix-agent "*"(protocol "*")") ;;
  *) fail "unexpected --version output: $version" ;;
esac
echo "check-agent-static: ok, $size of $budget bytes, $version"
