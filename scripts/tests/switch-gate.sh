#!/usr/bin/env bash
# Tests scripts/switch-gate.sh against a stub conformance binary.
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
gate="$root/scripts/switch-gate.sh"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT

stub="$work/conformance"
cat > "$stub" <<'STUB'
#!/bin/sh
echo "args: $*"
printf '%s\n' "$STUB_REPORT"
exit "${STUB_EXIT:-0}"
STUB
chmod +x "$stub"
export SWITCH_GATE_BIN="$stub"

fail() { echo "FAIL: $1" >&2; exit 1; }

# 1. Only a PASS report with exit 0 prints PASS.
out="$(STUB_REPORT='gate: PASS' "$gate" --full)" || fail "pass run exited non-zero"
[ "$(printf '%s\n' "$out" | tail -n 1)" = "SWITCH GATE: PASS" ] || fail "no PASS line: $out"
printf '%s\n' "$out" | grep -q 'args: gate\|args: --full' || fail "the tier was not passed on: $out"

# 2. A failing report prints the counts and names, and exits 1.
status=0
out="$(STUB_EXIT=1 STUB_REPORT='gate: FAIL (1 failed, 1 not evaluated: e, c)' "$gate")" || status=$?
[ "$status" -eq 1 ] || fail "failing run exited $status"
[ "$(printf '%s\n' "$out" | tail -n 1)" = "SWITCH GATE: FAIL (1 failed, 1 not evaluated: e, c)" ] || fail "wrong FAIL line: $out"

# 3. A PASS report with a non-zero exit is not a pass.
status=0
out="$(STUB_EXIT=3 STUB_REPORT='gate: PASS' "$gate")" || status=$?
[ "$status" -eq 1 ] || fail "pass report with failing exit exited $status"
printf '%s\n' "$out" | tail -n 1 | grep -q '^SWITCH GATE: FAIL' || fail "pass report with failing exit printed PASS"

# 4. No verdict, a partial run and an unknown argument never pass.
status=0
out="$(STUB_REPORT='nothing useful' "$gate")" || status=$?
[ "$status" -eq 1 ] && printf '%s\n' "$out" | tail -n 1 | grep -q '^SWITCH GATE: FAIL' || fail "no verdict passed"
status=0
out="$(STUB_REPORT='gate: PARTIAL (a subset ran; failed [], not evaluated [])' "$gate")" || status=$?
[ "$status" -eq 1 ] && printf '%s\n' "$out" | tail -n 1 | grep -q '^SWITCH GATE: FAIL' || fail "partial run passed"
status=0
STUB_REPORT='gate: PASS' "$gate" --only a > /dev/null 2>&1 || status=$?
[ "$status" -eq 2 ] || fail "--only a was accepted (exit $status)"

echo "switch-gate: 4 groups passed"
