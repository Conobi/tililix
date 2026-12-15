#!/usr/bin/env bash
# Dumps Ghostty's compiled Unicode property table as a range-encoded golden.
#
#   scripts/ghostty-props-dump/run.sh <output-file> [ghostty-checkout]
#
# The checkout defaults to the submodule. The five Zig files next to this script are verbatim
# copies of the checkout's own files; the script refuses to run when one differs, so the output
# is always the compiled table of exactly that commit. Needs `zig` 0.17.x on PATH and network
# for the first run (the pinned uucode package). Builds in $GPD_WORK (default: a directory
# under $TMPDIR), never inside the repository.
set -euo pipefail

UCD_VERSION=18.0.0 # the Unicode version of the pinned uucode package

here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
out=${1:?usage: run.sh <output-file> [ghostty-checkout]}
ghostty=${2:-$here/../../crates/tililix-vt/ghostty}
work=${GPD_WORK:-${TMPDIR:-/tmp}/ghostty-props-dump}

for pair in \
  "uucode_config.zig:src/build/uucode_config.zig" \
  "props.zig:src/unicode/props.zig" \
  "lut.zig:src/unicode/lut.zig" \
  "props_uucode.zig:src/unicode/props_uucode.zig" \
  "props_table.zig:src/unicode/props_table.zig"; do
  copy=${pair%%:*}
  original=${pair#*:}
  cmp -s "$here/$copy" "$ghostty/$original" || {
    echo "run.sh: $copy differs from $ghostty/$original; recopy it verbatim" >&2
    exit 1
  }
done

commit=$(git -C "$ghostty" rev-parse HEAD)
rm -rf "$work"
mkdir -p "$work/src" "$work/cache" "$work/prefix"
cp "$here"/*.zig "$here"/build.zig.zon "$work/src/"

zig build --build-file "$work/src/build.zig" --cache-dir "$work/cache" --prefix "$work/prefix" \
  -Dghostty_commit="$commit" -Ducd_version="$UCD_VERSION"
"$work/prefix/bin/props-dump" >"$out"
echo "run.sh: wrote $out ($(wc -c <"$out") bytes, ghostty $commit)" >&2
