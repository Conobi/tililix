#!/usr/bin/env bash
# Tests packaging/build/src.sh on a throwaway repository with a stand-in Ghostty
# submodule: the tarball carries a VERSION file (X.Y.Z and one newline) at its root,
# next to .release-date, and nothing else about the version leaks in.
# Usage: packaging/tests/src.sh   (needs git, tar and zstd)
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
fail=0
ok() { echo "ok   $1"; }
bad() { echo "FAIL $1"; fail=1; }
g() { git -c core.hooksPath=/dev/null -c user.name=t -c user.email=t@example.org -c commit.gpgsign=false "$@"; }

repo="$tmp/repo"
sub=crates/tililix-vt/ghostty
mkdir -p "$repo/packaging/build" "$repo/$sub"
cp "$root/packaging/build/src.sh" "$root/packaging/build/common.sh" "$repo/packaging/build/"
echo "// stand-in" >"$repo/$sub/build.zig"
g -C "$repo/$sub" init -q
g -C "$repo/$sub" add build.zig
g -C "$repo/$sub" commit -q -m "stand-in submodule"
g -C "$repo" init -q
echo "stand-in" >"$repo/README"
g -C "$repo" add README packaging
g -C "$repo" update-index --add --cacheinfo "160000,$(g -C "$repo/$sub" rev-parse HEAD),$sub"
g -C "$repo" commit -q -m "stand-in repository"

dist="$tmp/dist"
TILILIX_VERSION=9.8.7 TILILIX_RELEASE_DATE=2026-01-02 TILILIX_DIST="$dist" "$repo/packaging/build/src.sh" >/dev/null
tarball="$dist/tililix-9.8.7-src.tar.zst"
[ -f "$tarball" ] || { bad "no tarball written"; exit 1; }

member() { zstd -dc "$tarball" | tar -xO "tililix-9.8.7/$1"; }
if [ "$(member VERSION | od -An -c | tr -d ' ')" = '9.8.7\n' ]; then ok "VERSION holds X.Y.Z and one newline"; else bad "VERSION content"; fi
if [ "$(member .release-date)" = 2026-01-02 ]; then ok ".release-date is still there"; else bad ".release-date content"; fi
if member "$sub/build.zig" >/dev/null; then ok "the submodule is still in the tarball"; else bad "submodule missing"; fi
exit "$fail"
