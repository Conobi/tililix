#!/usr/bin/env bash
# Runs the engine switch gate and prints one verdict line.
# usage: scripts/switch-gate.sh [--smoke | --full | --nightly] [--first-run]
#
# Check (e) measures CPU time against libghostty and is meant for a quiet machine: it prints the
# one-minute load average, and a load above half the CPUs is flagged as not reliable.
#
# The checks live in the conformance binary; this script only starts it, passes the tier on and
# turns its report into the final line. PASS is printed only when the binary exits 0 and its own
# report ends in `gate: PASS`.
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"

args=()
for a in "$@"; do
  case "$a" in
    --smoke | --full | --nightly | --first-run) args+=("$a") ;;
    *)
      echo "usage: scripts/switch-gate.sh [--smoke | --full | --nightly] [--first-run]" >&2
      exit 2
      ;;
  esac
done

# SWITCH_GATE_BIN names the conformance binary; unset, it is built and run through cargo.
cmd=()
if [ -n "${SWITCH_GATE_BIN:-}" ]; then
  cmd=("$SWITCH_GATE_BIN" gate)
else
  cmd=(cargo run --release --quiet --manifest-path "$root/conformance/Cargo.toml" --locked --bin conformance -- gate)
  if ! command -v zig > /dev/null 2>&1 && command -v nix > /dev/null 2>&1; then
    cmd=(nix develop "$root" --command "${cmd[@]}")
  fi
fi

report="$(mktemp)"
trap 'rm -f "$report"' EXIT

status=0
"${cmd[@]}" ${args[@]+"${args[@]}"} 2>&1 | tee "$report" || status=${PIPESTATUS[0]}

last="$(grep '^gate: ' "$report" | tail -n 1 || true)"
if [ "$status" -eq 0 ] && [ "$last" = "gate: PASS" ]; then
  echo "SWITCH GATE: PASS"
  exit 0
fi

case "$last" in
  "gate: FAIL ("*) echo "SWITCH GATE: FAIL (${last#gate: FAIL (}" ;;
  "gate: PARTIAL"*) echo "SWITCH GATE: FAIL (partial run, not evaluated: see above)" ;;
  *) echo "SWITCH GATE: FAIL (the gate did not report a verdict)" ;;
esac
exit 1
