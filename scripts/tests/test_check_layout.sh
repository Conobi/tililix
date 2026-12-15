#!/usr/bin/env bash
# Tests scripts/check-layout.sh against fixture `cargo metadata` JSON and a fake cargo.
# usage: scripts/tests/test_check_layout.sh
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
script="$root/scripts/check-layout.sh"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
fail=0

expect() { # description expected-exit command...
  local desc="$1" want="$2" code=0
  shift 2
  "$@" >"$work/out" 2>"$work/err" || code=$?
  if [ "$code" = "$want" ]; then
    echo "ok   $desc"
  else
    echo "FAIL $desc: exit $code, expected $want"
    sed 's/^/     /' "$work/err"
    fail=1
  fi
}

product_json() { # package name...
  jq -n '{packages: ($ARGS.positional | map({name: ., id: ("p#" + .)}))}' --args "$@"
}

conformance_json() { # workspace_root member...
  local ws="$1"
  shift
  jq -n --arg ws "$ws" '
    def pkg($n; $dir): {name: $n, id: ("p#" + $n), source: null,
                        manifest_path: ("/r/" + $dir + "/Cargo.toml")};
    {workspace_root: $ws,
     packages: [pkg("tililix-conformance"; "conformance"),
                pkg("tililix-engine"; "crates/tililix-engine"),
                pkg("tililix-vt"; "crates/tililix-vt")],
     workspace_members: ($ARGS.positional | map("p#" + .))}' --args "$@"
}

product_json tililix-engine tililix-core tililix-vt >"$work/product-ok.json"
product_json tililix-engine tililix-core tililix-conformance >"$work/product-with-conformance.json"
product_json tililix-core tililix-vt >"$work/product-no-engine.json"
conformance_json /r/conformance tililix-conformance >"$work/conf-ok.json"
conformance_json /r/conformance tililix-conformance tililix-engine >"$work/conf-two-members.json"
conformance_json /r tililix-conformance >"$work/conf-wrong-root.json"

expect "metadata: engine present, no conformance crate" 0 "$script" metadata --file "$work/product-ok.json"
expect "metadata: a conformance crate in the product fails" 1 "$script" metadata --file "$work/product-with-conformance.json"
expect "metadata: a missing engine fails" 1 "$script" metadata --file "$work/product-no-engine.json"
expect "metadata: --forbid tililix-vt fails while vt is a member" 1 \
  "$script" metadata --forbid tililix-vt --file "$work/product-ok.json"
expect "metadata: --forbid without a value is a usage error" 2 "$script" metadata --forbid

expect "conformance: one member, engine and vt by path" 0 "$script" conformance --file "$work/conf-ok.json"
expect "conformance: an extra member fails" 1 "$script" conformance --file "$work/conf-two-members.json"
expect "conformance: a workspace root outside conformance/ fails" 1 \
  "$script" conformance --file "$work/conf-wrong-root.json"

mkdir -p "$work/zigbin" "$work/tools"
printf '#!/bin/sh\nexit 0\n' >"$work/zigbin/zig"
chmod +x "$work/zigbin/zig"
cat >"$work/tools/cargo" <<'INNER'
#!/bin/sh
{ echo "ARGS $*"; echo "PATH $PATH"; echo "ZIG_PATH ${ZIG_PATH-unset}"; } >> "$RECORD"
INNER
chmod +x "$work/tools/cargo"
fake() { env RECORD="$work/rec" PATH="$work/zigbin:$PATH" ZIG_PATH=/x/zig CARGO="$work/tools/cargo" "$@"; }

: >"$work/rec"
expect "no-zig: builds the named crate" 0 fake "$script" no-zig -p tililix-engine
expect_in() { # description file text
  if grep -qF -- "$3" "$2"; then echo "ok   $1"; else echo "FAIL $1: \`$3\` not in $2"; sed 's/^/     /' "$2"; fail=1; fi
}
expect_in "no-zig: runs cargo test --no-run --locked on the package" "$work/rec" \
  "ARGS test --no-run --locked -p tililix-engine --manifest-path $root/Cargo.toml"
expect_in "no-zig: ZIG_PATH is unset for cargo" "$work/rec" "ZIG_PATH unset"
recorded_path="$(sed -n 's/^PATH //p' "$work/rec")"
if (PATH="$recorded_path"; command -v zig >/dev/null 2>&1); then
  echo "FAIL no-zig: zig is still reachable in the PATH given to cargo"
  fail=1
else
  echo "ok   no-zig: no zig on the PATH given to cargo"
fi
: >"$work/rec"
expect "no-zig: --workspace is accepted" 0 fake "$script" no-zig --workspace
expect_in "no-zig: --workspace is passed through" "$work/rec" "--workspace --manifest-path"
expect "no-zig: no package is a usage error" 2 fake "$script" no-zig

: >"$work/rec"
expect "deny: runs on both manifests" 0 fake "$script" deny
expect_in "deny: product lock" "$work/rec" \
  "ARGS deny --manifest-path $root/Cargo.toml --config $root/deny.toml check licenses"
expect_in "deny: conformance lock" "$work/rec" \
  "ARGS deny --manifest-path $root/conformance/Cargo.toml --config $root/deny.toml check licenses"

expect "an unknown mode is a usage error" 2 "$script" nope
expect "no mode is a usage error" 2 "$script"

[ "$fail" = 0 ] && echo "all layout script tests passed"
exit "$fail"
