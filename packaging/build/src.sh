#!/usr/bin/env bash
# Deterministic tililix-<ver>-src.tar.zst: `git archive` of HEAD plus the Ghostty
# submodule (GitHub's tag archive lacks it). Only committed files are included.
# Contains .release-date so builds from the tarball need no git, and VERSION (X.Y.Z)
# so the compiler knows the release without TILILIX_VERSION.
# Needs TILILIX_VERSION; writes into $TILILIX_DIST (default <repo>/dist).
set -euo pipefail
# shellcheck source=packaging/build/common.sh
source "$(dirname "${BASH_SOURCE[0]}")/common.sh"
require_version
dist="${TILILIX_DIST:-$ROOT/dist}"
name="tililix-$TILILIX_VERSION"
sub="crates/tililix-vt/ghostty"

if [ -n "$(git -C "$ROOT" status --porcelain --untracked-files=no)" ]; then
  echo "src.sh: warning: uncommitted changes are NOT in the tarball (it is built from HEAD)" >&2
fi
[ -e "$ROOT/$sub/.git" ] || die "submodule not initialised: git submodule update --init"
commit="$(git -C "$ROOT" ls-tree HEAD "$sub" | awk '{print $3}')"
[ -n "$commit" ] || die "HEAD records no commit for $sub"
git -C "$ROOT/$sub" cat-file -e "$commit^{commit}" ||
  die "submodule commit $commit is not available locally: git submodule update"

work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
mkdir -p "$work/$name"
git -C "$ROOT" archive HEAD | tar -x -C "$work/$name"
mkdir -p "$work/$name/$sub"
git -C "$ROOT/$sub" archive "$commit" | tar -x -C "$work/$name/$sub"
release_date >"$work/$name/.release-date"
printf '%s\n' "$TILILIX_VERSION" >"$work/$name/VERSION"

mkdir -p "$dist"
out="$dist/$name-src.tar.zst"
rm -f "$out"
tar -C "$work" --sort=name --mtime="@$(source_date_epoch)" \
  --owner=0 --group=0 --numeric-owner --format=posix \
  --pax-option=delete=atime,delete=ctime -cf - "$name" |
  zstd -19 -T0 -q -f -o "$out.part"
mv "$out.part" "$out"
echo "src.sh: $out"
