#!/usr/bin/env bash
# Tests scripts/pgo.sh with stand-ins for rustc, cargo and llvm-profdata: the three TILILIX_PGO
# modes, the refusals, the flags it appends and the check that the app's engine took the
# profile. That check also runs on the real toolchain, over a tiny workspace, where there is one.
# Usage: packaging/tests/pgo.sh   (run from anywhere)
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
mkdir "$tmp/bin"
fail=0
ok() { echo "ok   $1"; }
bad() { echo "FAIL $1"; fail=1; }

# A rustc of LLVM 99, so that no real llvm-profdata of the machine can match.
cat >"$tmp/bin/rustc" <<'SH'
#!/bin/sh
case "$1" in
  -vV) printf 'host: x86_64-unknown-linux-gnu\nLLVM version: 99.1.0\n' ;;
  --print) echo /nonexistent ;;
esac
SH
# cargo logs the rustflags and arguments of each call, then reports artifacts as
# --message-format=json-render-diagnostics does.
cat >"$tmp/bin/cargo" <<'SH'
#!/usr/bin/env bash
printf 'call %s\nRUSTFLAGS=%s\nCARGO_BUILD_RUSTFLAGS=%s\n' "$*" "${RUSTFLAGS-unset}" "${CARGO_BUILD_RUSTFLAGS-unset}" >>"$FAKE/calls"
# The build that uses a profile, as opposed to the one that records it.
use=""
case "${RUSTFLAGS-}${CARGO_BUILD_RUSTFLAGS-}" in *-Cprofile-use=*) use=1 ;; esac
# The engine has another file name there, as cargo gives when the hash covers the rustflags.
rlib="$FAKE/libtililix_engine-aaaa.rlib"
[ -z "$use" ] || rlib="$FAKE/libtililix_engine-bbbb.rlib"
printf 'x\0_ZN14tililix_engine1f1%s\0y' "${FAKE_APP_CRATE:-17haaaaE}" >"$rlib"
case "$*" in
  *tililix-engine-train*)
    dir="$FAKE/trainer${use:+-used}"
    mkdir -p "$dir"
    printf '#!/bin/sh\n: >"$LLVM_PROFILE_FILE"\n' >"$dir/tililix-engine-train"
    chmod +x "$dir/tililix-engine-train"
    printf '{"executable":null,"filenames":["%s"]}\n{"executable":"%s"}\n' "$rlib" "$dir/tililix-engine-train" ;;
  *json-render-diagnostics*) printf '{"filenames":["%s"]}\n' "$rlib" ;;
esac
if [ -n "$use" ] && [ -n "${FAKE_WARNING:-}" ]; then echo "$FAKE_WARNING" >&2; fi
SH
cat >"$tmp/bin/llvm-profdata" <<'SH'
#!/usr/bin/env bash
case "$1" in
  --version) echo "  LLVM version ${FAKE_PROFDATA_LLVM:-99}.1.0" ;;
  merge) out=""; while [ $# -gt 0 ]; do [ "$1" = -o ] && out="$2"; shift; done; echo profile >"$out" ;;
  show) for ((i = 0; i < ${FAKE_FUNCTIONS:-200}; i++)); do echo "  _ZN14tililix_engine1f${i}17haaaaE:"; done ;;
esac
SH
chmod +x "$tmp/bin/"*

# run NAME VAR=VALUE... -- ARGS: pgo.sh in a clean environment; sets $status, $out, $err.
run() {
  local vars=()
  FAKE="$tmp/$1"
  shift
  while [ "$1" != -- ]; do vars+=("$1"); shift; done
  shift
  mkdir -p "$FAKE"
  : >"$FAKE/calls"
  status=0
  env -i PATH="$tmp/bin:$PATH" HOME="$tmp" FAKE="$FAKE" CARGO_TARGET_DIR="$FAKE/target" ${vars[@]+"${vars[@]}"} \
    "$root/scripts/pgo.sh" "$@" >"$FAKE/out" 2>"$FAKE/err" || status=$?
  out="$(<"$FAKE/out")"
  err="$(<"$FAKE/err")"
  calls="$(<"$FAKE/calls")"
}
expect() { # description, condition as a command
  local name="$1"
  shift
  if "$@"; then ok "$name"; else bad "$name (status $status): $err"; fi
}
# shellcheck disable=SC2329 # called through expect
has() { grep -qF -- "$2" <<<"$1"; }
# shellcheck disable=SC2329 # called through expect
lacks() { ! has "$1" "$2"; }

run profile -- profile --locked
expect "profile succeeds" test "$status" = 0
expect "profile prints the path of the profile alone" test -f "$out"
expect "the trainer is instrumented" has "$calls" "-Cprofile-generate=$tmp/profile/target/pgo/raw"
expect "cargo arguments reach the trainer's build" has "$calls" "--locked"
first="${out##*/}"
run profile-again -- profile
expect "the same counts give the same profile name" test "${out##*/}" = "$first"

run trainer -- trainer --locked
expect "trainer succeeds" test "$status" = 0
expect "trainer prints the path of the rebuilt trainer alone" test "$out" = "$tmp/trainer/trainer-used/tililix-engine-train"
expect "the trainer is rebuilt with the profile" has "$calls" "-Cprofile-use=$tmp/trainer/target/pgo/"
expect "the app is not built" lacks "$calls" "tililix-gtk"
expect "trainer says the check passed" has "$err" "the engine was built with the profile"
run trainer-mismatch TILILIX_PGO=auto FAKE_APP_CRATE=17hbbbbE -- trainer
expect "another engine crate fails trainer in every mode" test "$status:$out" = 1:
run trainer-hash 'FAKE_WARNING=warning: f: function control flow change detected (hash mismatch) _ZN14tililix_engine1f' -- trainer
expect "an engine hash mismatch fails trainer" test "$status:$out" = 1:
run trainer-no-tool FAKE_PROFDATA_LLVM=98 -- trainer
expect "trainer never falls back to a plain build" test "$status:$out:$calls" = 3::
run trainer-off TILILIX_PGO=off -- trainer
expect "TILILIX_PGO=off does not make trainer plain" has "$calls" "-Cprofile-use="

run build RUSTFLAGS=--remap-path-prefix=/a=/b TILILIX_PGO=require -- build --frozen
expect "build succeeds" test "$status" = 0
expect "existing RUSTFLAGS stay in front" has "$calls" "RUSTFLAGS=--remap-path-prefix=/a=/b -Cprofile-use=$tmp/build/target/pgo/"
expect "the app is built" has "$calls" "-p tililix-gtk"
expect "the check passed" has "$err" "the engine was built with the profile"

run build-config CARGO_BUILD_RUSTFLAGS=--remap-path-prefix=/a=/b TILILIX_PGO=require -- build
expect "existing CARGO_BUILD_RUSTFLAGS stay" has "$calls" "CARGO_BUILD_RUSTFLAGS=--remap-path-prefix=/a=/b -Cprofile-use="
expect "RUSTFLAGS is not introduced, which would hide them" lacks "$calls" "RUSTFLAGS=-C"

for mode in auto require; do
  run "mismatch-$mode" TILILIX_PGO=$mode FAKE_APP_CRATE=17hbbbbE -- build
  expect "$mode: another engine crate is reported" has "$err" "has none of the trained functions"
  if [ $mode = require ]; then
    expect "require: another engine crate fails the build" test "$status" = 1
  else
    expect "auto: another engine crate only warns" test "$status" = 0
  fi
done
run hash TILILIX_PGO=require 'FAKE_WARNING=warning: f: function control flow change detected (hash mismatch) _ZN14tililix_engine1f' -- build
expect "require: an engine hash mismatch fails the build" test "$status" = 1
run other-hash TILILIX_PGO=require 'FAKE_WARNING=warning: f: function control flow change detected (hash mismatch) _ZN3png1f' -- build
expect "a mismatch outside the engine is not ours to judge" test "$status" = 0
run untrained TILILIX_PGO=auto FAKE_FUNCTIONS=3 -- build
expect "a profile without the engine fails in every mode" test "$status" = 1

run no-tool-auto FAKE_PROFDATA_LLVM=98 -- build
expect "auto: a mismatched llvm-profdata gives a build" test "$status" = 0
expect "auto: and says why" has "$err" "no llvm-profdata of LLVM 99"
expect "auto: the app is built without the profile" lacks "$calls" "-Cprofile"
run no-tool-require FAKE_PROFDATA_LLVM=98 TILILIX_PGO=require -- build
expect "require: a mismatched llvm-profdata fails" test "$status" = 1
expect "require: nothing is built" test -z "$calls"
run no-tool-profile FAKE_PROFDATA_LLVM=98 -- profile
expect "profile exits 3 when none can be made" test "$status" = 3
run cross -- build --target aarch64-unknown-linux-gnu
expect "a cross build is built plainly" lacks "$calls" "-Cprofile"
run off TILILIX_PGO=off -- build
expect "off: one plain build" test "$status:$(grep -c '^call' "$tmp/off/calls")" = 0:1
run typo TILILIX_PGO=required -- build
expect "an unknown mode is refused" test "$status" = 1

# The same check with the real cargo, rustc and llvm-profdata, on a workspace with the names of
# ours and nothing in it: what cargo puts in names and hashes changes between its versions.
real_profdata() {
  local major host found
  major="$(rustc -vV | sed -n 's/^LLVM version: \([0-9]*\).*/\1/p')"
  host="$(rustc -vV | sed -n 's/^host: //p')"
  for found in "${TILILIX_LLVM_PROFDATA:-}" "$(rustc --print sysroot)/lib/rustlib/$host/bin/llvm-profdata" \
    "llvm-profdata-$major" llvm-profdata; do
    if [ -n "$found" ] && "$found" --version 2>/dev/null | grep -q "LLVM version $major\."; then
      command -v "$found"
      return 0
    fi
  done
  return 1
}
# real NAME DEPENDENCY: builds a workspace whose app depends on the engine as DEPENDENCY says; sets $status, $err.
real() {
  local ws="$tmp/real-$1" name
  mkdir -p "$ws/scripts"
  cp "$root/scripts/pgo.sh" "$ws/scripts/"
  printf '[workspace]\nresolver = "2"\nmembers = ["crates/*"]\n' >"$ws/Cargo.toml"
  for name in tililix-engine tililix-engine-train tililix-gtk; do
    mkdir -p "$ws/crates/$name/src"
    printf '[package]\nname = "%s"\nversion = "0.0.0"\nedition = "2021"\n' "$name" >"$ws/crates/$name/Cargo.toml"
    printf 'fn main() { println!("{}", tililix_engine::work(std::env::args().count() as u64)); }\n' >"$ws/crates/$name/src/main.rs"
  done
  rm "$ws/crates/tililix-engine/src/main.rs"
  printf '[features]\nextra = []\n' >>"$ws/crates/tililix-engine/Cargo.toml"
  printf '#[inline(never)]\npub fn work(n: u64) -> u64 { (0..n * 1000).filter(|i| i %% 3 == 0).sum() }\n' >"$ws/crates/tililix-engine/src/lib.rs"
  printf '[dependencies]\ntililix-engine = { path = "../tililix-engine" }\n' >>"$ws/crates/tililix-engine-train/Cargo.toml"
  printf '[dependencies]\ntililix-engine = %s\n' "$2" >>"$ws/crates/tililix-gtk/Cargo.toml"
  status=0
  err="$(CARGO_TARGET_DIR="$ws/target" TILILIX_LLVM_PROFDATA="$profdata" TILILIX_PGO=require \
    TILILIX_PGO_MIN_FUNCTIONS=1 "$ws/scripts/pgo.sh" build --offline 2>&1)" || status=$?
}
if command -v cargo >/dev/null && command -v rustc >/dev/null && profdata="$(real_profdata)"; then
  real same '{ path = "../tililix-engine" }'
  expect "$(cargo --version): the same engine takes the profile" test "$status" = 0
  real feature '{ path = "../tililix-engine", features = ["extra"] }'
  expect "$(cargo --version): an engine with another feature is refused" has "$status $err" "has none of the trained functions"
else
  echo "skip the real toolchain: no cargo, or no llvm-profdata of rustc's LLVM"
fi

# The release builds must ask for the profile.
# shellcheck disable=SC2016 # the text searched for, not to be expanded
expect "common.sh requires it" grep -q 'TILILIX_PGO="${TILILIX_PGO:-require}" scripts/pgo.sh build --locked' "$root/packaging/build/common.sh"
expect "arch.sh requires it" grep -q 'TILILIX_PGO=require .*makepkg' "$root/packaging/build/arch.sh"
expect "the PKGBUILD builds through pgo.sh" grep -qx '  scripts/pgo.sh build --frozen' "$root/packaging/arch/tililix/PKGBUILD"
expect "the Nix package requires it" grep -q 'TILILIX_PGO = "require";' "$root/packaging/nix/package.nix"
expect "the build images carry llvm-tools" grep -q -- '--component llvm-tools' "$root/packaging/containers/install-rustup.sh"
exit "$fail"
