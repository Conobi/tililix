#!/usr/bin/env bash
# Tests .github/scripts/check-cache-hit.sh and cachix-push.sh against fake nix/cachix binaries.
# usage: test_cachix_scripts.sh [check|push]   (no argument runs both)
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
check="$root/.github/scripts/check-cache-hit.sh"
push="$root/.github/scripts/cachix-push.sh"
work="$(mktemp -d)"
trap 'chmod -R u+w "$work" 2>/dev/null; rm -rf "$work"' EXIT
mkdir "$work/bin"
rev=0123456789abcdef0123456789abcdef01234567
out_path=/nix/store/aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa-tililix-dev
arch="$(uname -m)-linux"

export CALLS="$work/calls" DRY_OUT="$work/dry" GITHUB_STEP_SUMMARY="$work/summary"
export GITHUB_REPOSITORY=Conobi/tililix CACHIX_CACHE=tililix
export PATH="$work/bin:$PATH"
: > "$CALLS"

cat > "$work/bin/nix" <<EOF
#!/bin/sh
echo "nix \$*" >> "\$CALLS"
echo "nix-token:\${CACHIX_AUTH_TOKEN:-unset}" >> "\$CALLS"
case "\$*" in
  *--print-out-paths*)
    [ "\${FAKE_FAIL:-}" = nix ] && exit 1
    echo "\${FAKE_OUT:-$out_path}" ;;
  *--dry-run*)
    [ "\${FAKE_FAIL:-}" = dry ] && { echo "error: boom" >&2; exit 1; }
    for a in "\$@"; do case "\$a" in local\?root=*) r="\${a#local?root=}"; mkdir -p "\$r/nix/store/x-source/sub"; touch "\$r/nix/store/x-source/sub/f"; chmod -R a-w "\$r/nix/store/x-source" ;; esac; done
    cat "\$DRY_OUT" ;;
  *path-info*) printf '%s\t12345\n' $out_path ;;
esac
EOF
cat > "$work/bin/cachix" <<'EOF'
#!/bin/sh
echo "cachix $*" >> "$CALLS"
echo "cachix-token:${CACHIX_AUTH_TOKEN:-unset}" >> "$CALLS"
[ "${FAKE_FAIL:-}" = "$1" ] && exit 1
exit 0
EOF
chmod +x "$work/bin/"*

fails=0
ok()  { printf 'ok   %s\n' "$1"; }
bad() { printf 'FAIL %s\n' "$1" >&2; fails=$((fails + 1)); }
expect_pass() { local n=$1; shift; if "$@" >"$work/out" 2>&1; then ok "$n"; else bad "$n"; cat "$work/out" >&2; fi; }
expect_fail() { local n=$1; shift; if "$@" >"$work/out" 2>&1; then bad "$n (succeeded)"; else ok "$n"; fi; }
called()     { if grep -qxF -- "$1" "$CALLS"; then ok "$2"; else bad "$2 (missing: $1)"; fi; }
reset()      { : > "$CALLS"; : > "$GITHUB_STEP_SUMMARY"; }

test_check() {
  local ref="github:Conobi/tililix/$rev"
  printf 'these 2 derivations will be built:\n  /nix/store/x-tililix.drv\n' > "$DRY_OUT"
  expect_fail "check: fails when a build is needed" "$check" "$ref"
  : > "$DRY_OUT"
  expect_fail "check: fails when nothing is fetched" "$check" "$ref"
  printf 'this path will be fetched (9 MiB download, 30 MiB unpacked):\n  %s\n' "$out_path" > "$DRY_OUT"
  expect_pass "check: passes on download only" "$check" "$ref"
  mkdir -p "$work/tmp"
  expect_pass "check: passes although nix left read-only store paths" env TMPDIR="$work/tmp" "$check" "$ref"
  if [ -z "$(ls -A "$work/tmp")" ]; then ok "check: removes its temporary store"; else bad "check: removes its temporary store"; fi
  # shellcheck disable=SC2016  # the literal $( ) is the injection attempt
  expect_fail "check: refuses a malformed ref" "$check" 'github:a/b/$(id)'
  expect_fail "check: a failing dry run fails" env FAKE_FAIL=dry "$check" "$ref"
  expect_fail "check: refuses a branch ref" "$check" 'github:Conobi/tililix/main'
}

test_push() {
  reset
  expect_pass "push: tag build, push, pin" env "$push" "$rev" v1.1.0
  called "nix build --no-link --print-out-paths -L github:Conobi/tililix/$rev#tililix" "push: builds the pure github: ref"
  called "cachix push tililix $out_path" "push: uploads the output"
  called "cachix pin tililix v1.1.0-$arch $out_path" "push: pins a tag without expiry"

  reset
  expect_pass "push: no pin" env "$push" "$rev"
  if grep -q '^cachix pin' "$CALLS"; then bad "push: no pin when none asked"; else ok "push: no pin when none asked"; fi

  reset
  expect_pass "push: token only reaches cachix" env CACHIX_AUTH_TOKEN=secret "$push" "$rev" v1.1.0
  if grep -q '^nix-token:secret' "$CALLS"; then bad "push: nix does not see the token"; else ok "push: nix does not see the token"; fi
  called "cachix-token:secret" "push: cachix sees the token"

  reset
  expect_fail "push: nix build failure fails" env FAKE_FAIL=nix "$push" "$rev" v1.1.0
  if grep -q '^cachix' "$CALLS"; then bad "push: failed build uploads nothing"; else ok "push: failed build uploads nothing"; fi

  reset
  expect_fail "push: upload failure fails" env FAKE_FAIL=push "$push" "$rev" v1.1.0
  if grep -q '^cachix pin' "$CALLS"; then bad "push: failed upload pins nothing"; else ok "push: failed upload pins nothing"; fi

  reset
  expect_fail "push: pin failure fails" env FAKE_FAIL=pin "$push" "$rev" v1.1.0

  reset
  if env FAKE_OUT='not a store path' "$push" "$rev" v1.1.0 >"$work/out" 2>&1; then rc=0; else rc=$?; fi
  if [ "$rc" -eq 2 ]; then ok "push: unexpected build output exits 2"; else bad "push: unexpected build output exits 2 (got $rc)"; fi
  if grep -q '^cachix' "$CALLS"; then bad "push: unexpected output uploads nothing"; else ok "push: unexpected output uploads nothing"; fi

  reset
  expect_fail "push: rejects a short revision" "$push" abc123
  expect_fail "push: rejects a ref-like revision" "$push" 'main;id'
  expect_fail "push: rejects a pin with a space" "$push" "$rev" 'v1 .0'
  expect_fail "push: rejects a bad repository" env GITHUB_REPOSITORY='a/b;c' "$push" "$rev"
  if [ -s "$CALLS" ]; then bad "push: rejected input runs nothing"; else ok "push: rejected input runs nothing"; fi
}

case "${1:-all}" in
  check) test_check ;;
  push) test_push ;;
  all) test_check; test_push ;;
  *) echo "usage: $0 [check|push]" >&2; exit 2 ;;
esac
[ "$fails" -eq 0 ] || { echo "$fails failed" >&2; exit 1; }
echo "all passed"
