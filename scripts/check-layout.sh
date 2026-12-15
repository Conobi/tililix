#!/usr/bin/env bash
# Layout checks for the two cargo workspaces: the product root and conformance/.
#
#   scripts/check-layout.sh metadata [--forbid CRATE]... [--file JSON]
#       The product workspace lists tililix-engine and none of the forbidden crates
#       (default: tililix-conformance; the cut-over adds --forbid tililix-vt).
#   scripts/check-layout.sh conformance [--file JSON]
#       conformance/ is its own workspace with exactly one member, tililix-conformance,
#       and reaches tililix-engine and tililix-vt by path.
#   scripts/check-layout.sh no-zig (-p CRATE... | --workspace)
#       Builds the tests of those crates with every `zig` removed from PATH and
#       ZIG_PATH unset (CI step workspace-builds-without-zig).
#   scripts/check-layout.sh deny
#       cargo deny check licenses on both locks with the one deny.toml (run it locally:
#       the CI dev shell has no cargo-deny).
#
# --file reads `cargo metadata` JSON from a file instead of running cargo (tests).
# Needs jq. CARGO overrides the cargo binary. Exit: 0 ok, 1 a check failed, 2 usage.
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cargo_bin="${CARGO:-cargo}"
farm=""

fail() { echo "check-layout: $*" >&2; exit 1; }
usage() { echo "usage: check-layout.sh metadata|conformance|no-zig|deny (see the header of this script)" >&2; exit 2; }

names_of() { jq -r '.packages[].name' <<<"$1"; }

cmd_metadata() {
  local forbid=() file="" json names n
  while [ $# -gt 0 ]; do
    case "$1" in
      --forbid) [ $# -ge 2 ] || usage; forbid+=("$2"); shift 2 ;;
      --file) [ $# -ge 2 ] || usage; file="$2"; shift 2 ;;
      *) usage ;;
    esac
  done
  [ ${#forbid[@]} -gt 0 ] || forbid=(tililix-conformance)
  if [ -n "$file" ]; then
    json="$(cat "$file")"
  else
    json="$("$cargo_bin" metadata --format-version 1 --no-deps --manifest-path "$root/Cargo.toml")"
  fi
  names="$(names_of "$json")"
  grep -qx 'tililix-engine' <<<"$names" || fail "the product workspace does not list tililix-engine"
  for n in "${forbid[@]}"; do
    if grep -qx -- "$n" <<<"$names"; then fail "the product workspace lists $n"; fi
  done
  echo "product workspace: ok"
}

cmd_conformance() {
  local file="" json members ws names n path
  while [ $# -gt 0 ]; do
    case "$1" in
      --file) [ $# -ge 2 ] || usage; file="$2"; shift 2 ;;
      *) usage ;;
    esac
  done
  if [ -n "$file" ]; then
    json="$(cat "$file")"
  else
    json="$("$cargo_bin" metadata --format-version 1 --locked --manifest-path "$root/conformance/Cargo.toml")"
  fi
  members="$(jq -r '.workspace_members as $m
    | [.packages[] | select(.id as $i | $m | index($i)) | .name] | sort | join(",")' <<<"$json")"
  [ "$members" = "tililix-conformance" ] \
    || fail "conformance workspace members are [$members], expected [tililix-conformance]"
  ws="$(jq -r '.workspace_root' <<<"$json")"
  case "$ws" in
    */conformance) ;;
    *) fail "the conformance workspace root is $ws, expected a path ending in /conformance" ;;
  esac
  names="$(names_of "$json")"
  for n in tililix-engine tililix-vt; do
    grep -qx -- "$n" <<<"$names" || fail "the conformance workspace does not resolve $n"
  done
  path="$(jq -r '.packages[] | select(.name == "tililix-engine") | .manifest_path' <<<"$json")"
  case "$path" in
    */crates/tililix-engine/Cargo.toml) ;;
    *) fail "tililix-engine resolves to $path, expected the product's crates/tililix-engine" ;;
  esac
  echo "conformance workspace: ok"
}

cmd_no_zig() {
  local pkgs=() dirs=() d clean="" cargo_path n=0
  while [ $# -gt 0 ]; do
    case "$1" in
      -p) [ $# -ge 2 ] || usage; pkgs+=(-p "$2"); shift 2 ;;
      --workspace) pkgs+=(--workspace); shift ;;
      *) usage ;;
    esac
  done
  [ ${#pkgs[@]} -gt 0 ] || usage
  cargo_path="$(command -v "$cargo_bin")" || fail "cargo not found"
  # A directory that holds zig (a system /usr/bin also holds rustc and cc) is replaced by a
  # directory of symlinks to everything in it except zig.
  farm="$(mktemp -d)"
  trap 'rm -rf "${farm:-}"' EXIT
  IFS=: read -ra dirs <<<"$PATH"
  for d in "${dirs[@]}"; do
    if [ -x "$d/zig" ]; then
      mkdir -p "$farm/$n"
      find "$d" -maxdepth 1 \( -type f -o -type l \) ! -name zig -exec ln -s {} "$farm/$n/" \; 2>/dev/null || true
      clean="${clean:+$clean:}$farm/$n"
      n=$((n + 1))
    else
      clean="${clean:+$clean:}$d"
    fi
  done
  if (PATH="$clean"; command -v zig >/dev/null 2>&1); then
    fail "zig is still reachable after cleaning PATH"
  fi
  env -u ZIG_PATH PATH="$clean" "$cargo_path" test --no-run --locked "${pkgs[@]}" \
    --manifest-path "$root/Cargo.toml"
}

cmd_deny() {
  "$cargo_bin" deny --manifest-path "$root/Cargo.toml" --config "$root/deny.toml" check licenses
  "$cargo_bin" deny --manifest-path "$root/conformance/Cargo.toml" --config "$root/deny.toml" check licenses
}

mode="${1:-}"
[ $# -gt 0 ] && shift
case "$mode" in
  metadata) cmd_metadata "$@" ;;
  conformance) cmd_conformance "$@" ;;
  no-zig) cmd_no_zig "$@" ;;
  deny) cmd_deny ;;
  *) usage ;;
esac
