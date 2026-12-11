#!/usr/bin/env bash
# Pushes one verified PKGBUILD + .SRCINFO pair to its AUR repository (ssh, key by key, pinned
# host key). Pushes exactly the release assets: nothing is regenerated here. A release whose
# files already match the AUR repository pushes nothing. The 0BSD LICENSE of the package
# sources comes from this script's own directory, i.e. the checked-out release tag.
# Usage: push.sh PKG ASSETS_DIR TAG          (TAG = vX.Y.Z; ASSETS_DIR holds PKGBUILD-PKG, SRCINFO-PKG)
# Environment: AUR_SSH_KEY_FILE (private key), AUR_KNOWN_HOSTS (known_hosts file),
#   AUR_REMOTE_BASE (default ssh://aur@aur.archlinux.org; the tests use a local directory).
set -euo pipefail

die() { echo "push: $*" >&2; exit 1; }
[ $# -eq 3 ] || die "usage: push.sh PKG ASSETS_DIR TAG"
pkg="$1" tag="$3"
assets="$(cd "$2" && pwd)" || die "no such directory: $2"
case "$pkg" in tililix | tililix-bin) ;; *) die "unknown package '$pkg'" ;; esac
[[ "$tag" =~ ^v([0-9]+\.[0-9]+\.[0-9]+)$ ]] || die "tag '$tag' is not vX.Y.Z"
version="${BASH_REMATCH[1]}"
: "${AUR_SSH_KEY_FILE:?}" "${AUR_KNOWN_HOSTS:?}"
remote="${AUR_REMOTE_BASE:-ssh://aur@aur.archlinux.org}/$pkg.git"
pkgbuild="$assets/PKGBUILD-$pkg" srcinfo="$assets/SRCINFO-$pkg"
license="$(dirname "${BASH_SOURCE[0]}")/LICENSE"
[ -f "$license" ] || die "missing $license"
[ -f "$pkgbuild" ] && [ -f "$srcinfo" ] || die "missing $pkgbuild or $srcinfo"
grep -qx "pkgver=$version" "$pkgbuild" || die "$pkgbuild is not version $version"
grep -qx "	pkgver = $version" "$srcinfo" || die "$srcinfo is not version $version"
grep -qx "pkgbase = $pkg" "$srcinfo" || die "$srcinfo is not for $pkg"
for f in "$pkgbuild" "$srcinfo"; do
  if grep -q '@[A-Za-z0-9_]*@' "$f"; then die "unfilled token in $f"; fi
done

# -F /dev/null: no user or system ssh config; paths are shell-quoted for git's shell.
printf -v GIT_SSH_COMMAND 'ssh -F /dev/null -i %q -o IdentitiesOnly=yes -o BatchMode=yes -o StrictHostKeyChecking=yes -o UserKnownHostsFile=%q -o GlobalKnownHostsFile=/dev/null' \
  "$AUR_SSH_KEY_FILE" "$AUR_KNOWN_HOSTS"
export GIT_SSH_COMMAND
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
git clone --quiet "$remote" "$work/repo"
cd "$work/repo"
git checkout --quiet -B master
cp "$pkgbuild" PKGBUILD
cp "$srcinfo" .SRCINFO
cp "$license" LICENSE
git add PKGBUILD .SRCINFO LICENSE
if git diff --cached --quiet; then
  echo "push: $pkg $version is already on the AUR"
  exit 0
fi
git -c core.hooksPath=/dev/null -c user.name=Conobi -c user.email=contact@cono.bi commit --quiet -m "Update to $version"
git -c core.hooksPath=/dev/null push --quiet origin HEAD:master
echo "push: $pkg $version pushed"
