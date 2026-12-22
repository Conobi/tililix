#!/usr/bin/env bash
# Profile-guided release build of the engine. tililix-engine-train, instrumented, feeds the
# engine generated terminal output; the profile it leaves is what the app is optimised with.
#
#   scripts/pgo.sh profile [CARGO_ARGS...]   record a profile and print its path (stdout)
#   scripts/pgo.sh build [CARGO_ARGS...]     release build of the app (tililix-gtk) with one
#   scripts/pgo.sh trainer [CARGO_ARGS...]   tililix-engine-train rebuilt with one, to time the
#                                            profile-guided engine; prints its path (stdout).
#                                            It never builds without one, whatever TILILIX_PGO.
#
# CARGO_ARGS (--locked, --frozen, --offline, --target T, ...) go to every cargo call, so the
# trainer and the app compile the very same engine unit. Existing rustflags are appended to.
#
# Environment:
#   TILILIX_PGO            require: any failure fails the build (our release packages).
#                          auto (default): without a usable profile, say why and build plainly.
#                          off: plain build.
#   TILILIX_LLVM_PROFDATA  llvm-profdata to use. Otherwise the one of rustc's llvm-tools
#                          component, then one on PATH; its LLVM major must be rustc's.
#   CARGO_TARGET_DIR, RUSTC  as for cargo.
#
# Exit: 0 ok; 1 failed; 2 usage; 3 (profile, trainer) no profile can be made here.
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
# The engine functions a profile must have counts for: far below what training runs
# (several hundred), far above what a trainer that fed the engine nothing would.
min_functions=${TILILIX_PGO_MIN_FUNCTIONS:-100}

say() { echo "pgo.sh: $*" >&2; }
die() { say "$*"; exit 1; }
# No profile is possible here: exit 3, which `build` in auto mode turns into a plain build.
unavailable() { say "no profile: $*"; exit 3; }

usage() {
  echo "usage: pgo.sh profile|build|trainer [CARGO_ARGS...] (see the header of this script)" >&2
  exit 2
}

# The --target of the cargo arguments, else $CARGO_BUILD_TARGET, else nothing.
requested_target() {
  local target="${CARGO_BUILD_TARGET:-}"
  while [ $# -gt 0 ]; do
    case "$1" in
      --target) target="${2:-}" ;;
      --target=*) target="${1#--target=}" ;;
    esac
    shift
  done
  printf '%s\n' "$target"
}

# llvm-profdata whose LLVM major is $1: raw profiles are only readable by a matching one.
find_profdata() {
  local major="$1" host="$2" candidate found
  local candidates=()
  if [ -n "${TILILIX_LLVM_PROFDATA:-}" ]; then
    candidates=("$TILILIX_LLVM_PROFDATA")
  else
    candidates=("$("${RUSTC:-rustc}" --print sysroot)/lib/rustlib/$host/bin/llvm-profdata"
      "llvm-profdata-$major" llvm-profdata)
  fi
  for candidate in "${candidates[@]}"; do
    command -v "$candidate" >/dev/null 2>&1 || continue
    found="$("$candidate" --version 2>/dev/null | sed -n 's/.*LLVM version \([0-9]*\)\..*/\1/p')"
    if [ "$found" = "$major" ]; then
      command -v "$candidate"
      return 0
    fi
    say "$candidate is LLVM ${found:-unknown}, rustc is LLVM $major: not usable"
  done
  return 1
}

# Appends rustflags to the one source cargo will read, so that the flags already set
# (distribution flags, path remapping) stay. Call in a subshell.
add_rustflags() {
  local host="$1" flag target_var
  shift
  target_var="CARGO_TARGET_$(printf '%s' "$host" | tr 'a-z.-' 'A-Z__')_RUSTFLAGS"
  for flag in "$@"; do
    if [ -n "${CARGO_ENCODED_RUSTFLAGS+x}" ]; then
      export CARGO_ENCODED_RUSTFLAGS="${CARGO_ENCODED_RUSTFLAGS:+$CARGO_ENCODED_RUSTFLAGS$'\x1f'}$flag"
    elif [ -n "${RUSTFLAGS+x}" ]; then
      export RUSTFLAGS="${RUSTFLAGS:+$RUSTFLAGS }$flag"
    elif [ -n "${!target_var+x}" ]; then
      export "$target_var=${!target_var:+${!target_var} }$flag"
    else
      # Merged by cargo with build.rustflags of any config file.
      export CARGO_BUILD_RUSTFLAGS="${CARGO_BUILD_RUSTFLAGS:+$CARGO_BUILD_RUSTFLAGS }$flag"
    fi
  done
}

# The path of the engine's rlib in cargo's JSON messages.
engine_rlib() {
  grep -o '"[^"]*/libtililix_engine-[0-9a-f]*\.rlib"' "$1" | tr -d '"' | sort -u
}

# Sets $work and $profile, and lists the trained engine functions in $work/functions.
# Exits 3 when it cannot.
record_profile() {
  local verbose host major target profdata trainer functions sum
  verbose="$("${RUSTC:-rustc}" -vV)" || unavailable "cannot run rustc"
  host="$(sed -n 's/^host: //p' <<<"$verbose")"
  major="$(sed -n 's/^LLVM version: \([0-9]*\).*/\1/p' <<<"$verbose")"
  [ -n "$host" ] && [ -n "$major" ] || unavailable "rustc -vV names no host or LLVM version"
  target="$(requested_target "$@")"
  [ -z "$target" ] || [ "$target" = "$host" ] ||
    unavailable "cross build for $target: the trainer cannot run on $host"
  profdata="$(find_profdata "$major" "$host")" ||
    unavailable "no llvm-profdata of LLVM $major (rustup component add llvm-tools, your distribution's llvm package, or TILILIX_LLVM_PROFDATA)"

  work="${CARGO_TARGET_DIR:-$root/target}"
  case "$work" in /*) ;; *) work="$root/$work" ;; esac
  work="$work/pgo"
  # Rustflags are split at spaces.
  case "$work" in *[[:space:]]*) unavailable "the target directory has a space in its path: $work" ;; esac
  mkdir -p "$work"
  rm -rf -- "$work/raw" "$work"/*.profdata

  (
    add_rustflags "$host" "-Cprofile-generate=$work/raw"
    cargo build --release -p tililix-engine-train --target-dir "$work/gen" \
      --message-format=json-render-diagnostics "$@" >"$work/trainer.json"
  ) || unavailable "the instrumented trainer does not build (see above)"
  trainer="$(sed -n 's/.*"executable":"\([^"]*tililix-engine-train\)".*/\1/p' "$work/trainer.json")"
  [ -x "$trainer" ] || die "cargo reported no trainer"

  # Build scripts and proc macros were instrumented too and have written their own counts.
  rm -rf -- "$work/raw"
  mkdir -p "$work/raw"
  LLVM_PROFILE_FILE="$work/raw/train.profraw" "$trainer" >&2 || unavailable "the trainer failed"
  # --sparse leaves out functions training never ran. With them in, the compiler would take
  # everything untrained (frame capture, search, reflow) for cold and optimise it for size.
  "$profdata" merge --sparse -o "$work/merged" "$work/raw/train.profraw" >&2 ||
    unavailable "llvm-profdata cannot read the raw profile"

  # A local function's record is "file;symbol" (":" before LLVM 17): only the symbol is kept.
  "$profdata" show --all-functions "$work/merged" |
    sed -n 's/^  \(.*tililix_engine.*\):$/\1/p' | sed 's/.*[;:]//' | sort -u >"$work/functions"
  functions="$(wc -l <"$work/functions")"
  [ "$functions" -ge "$min_functions" ] ||
    die "the profile has counts for only $functions engine functions (expected $min_functions or more)"
  # Named after its content: a changed profile changes the rustflags, so cargo rebuilds.
  sum="$(sha256sum "$work/merged")"
  profile="$work/${sum:0:16}.profdata"
  mv "$work/merged" "$profile"
  say "recorded $profile ($functions engine functions)"
}

build_plain() {
  (cd "$root" && cargo build --release -p tililix-gtk "$@")
}

# Release build of package $1 with $profile; check_applied is the proof that the engine took it.
build_with_profile() {
  local package="$1" host status=0
  shift
  host="$("${RUSTC:-rustc}" -vV | sed -n 's/^host: //p')"
  (
    add_rustflags "$host" "-Cprofile-use=$profile"
    # Diagnostics go to stderr and the log, cargo's JSON to the artifact list.
    { cargo build --release -p "$package" --message-format=json-render-diagnostics "$@" \
      2>&1 1>&3 | tee "$work/use.log" >&2; } 3>"$work/use.json"
  ) || status=$?
  [ "$status" = 0 ] || die "the profile-guided build failed"
}

# Fails unless the engine just built has the trained functions and no record went unused.
# Symbols carry the identity of their crate (features and dependencies included), so an engine
# resolved differently shares none of them. File names prove nothing: since they also depend on
# the rustflags with some cargo versions, trainer and app differ there by design.
check_applied() {
  local rlib shared=0
  rlib="$(engine_rlib "$work/use.json")"
  if [ -f "$rlib" ]; then
    shared="$({ grep -aoFf "$work/functions" "$rlib" || true; } | sort -u | wc -l)"
  fi
  if [ "$shared" = 0 ]; then
    say "the engine built (${rlib:-none}) has none of the trained functions: the profile does not apply." \
      "Trainer and app must resolve the same features for the engine and its dependencies."
    return 1
  fi
  if grep -E 'hash mismatch|control flow change' "$work/use.log" | grep -q tililix_engine; then
    say "the profile does not fit the engine's code (hash mismatch warnings above)"
    return 1
  fi
}

mode="${TILILIX_PGO:-auto}"
case "$mode" in require | auto | off) ;; *) die "TILILIX_PGO must be require, auto or off, got '$mode'" ;; esac
[ $# -ge 1 ] || usage
command="$1"
shift
cd "$root"

case "$command" in
  profile)
    record_profile "$@"
    printf '%s\n' "$profile"
    ;;
  build)
    if [ "$mode" = off ]; then
      say "TILILIX_PGO=off: plain release build"
      build_plain "$@"
      exit 0
    fi
    # A subshell, for record_profile to give up with `exit`; its variables come back by file.
    # Not behind `||`, which would switch errexit off inside it.
    state="$(mktemp)"
    trap 'rm -f "$state"' EXIT
    set +e
    (
      set -e
      record_profile "$@"
      declare -p work profile >"$state"
    )
    status=$?
    set -e
    if [ "$status" != 0 ]; then
      [ "$mode" = auto ] && [ "$status" = 3 ] || exit 1
      say "building without profile-guided optimisation: the app will be slower"
      build_plain "$@"
      exit 0
    fi
    # shellcheck source=/dev/null
    source "$state"
    build_with_profile tililix-gtk "$@"
    if check_applied; then
      say "the engine was built with the profile"
    elif [ "$mode" = require ]; then
      exit 1
    else
      say "warning: the build is usable but not profile-optimised"
    fi
    ;;
  trainer)
    record_profile "$@"
    # Its own target directory: a later plain build of the trainer must not replace this one.
    build_with_profile tililix-engine-train --target-dir "$work/use" "$@"
    check_applied || exit 1
    say "the engine was built with the profile"
    trainer="$(sed -n 's/.*"executable":"\([^"]*tililix-engine-train\)".*/\1/p' "$work/use.json")"
    [ -x "$trainer" ] || die "cargo reported no trainer"
    printf '%s\n' "$trainer"
    ;;
  *) usage ;;
esac
