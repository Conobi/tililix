#!/usr/bin/env bash
# Refuses to go on unless every named AUR package is free or already maintained by AUR_USER.
# A free name is allowed (the first push creates it); a package held by someone else or
# orphaned is not (an automated push must never adopt or fight for a name).
# Usage: check-names.sh AUR_USER PKG...
set -euo pipefail

die() { echo "check-names: $*" >&2; exit 1; }
[ $# -ge 2 ] || die "usage: check-names.sh AUR_USER PKG..."
user="$1"
shift
[[ "$user" =~ ^[A-Za-z0-9._-]+$ ]] || die "AUR_USER is not a valid AUR user name: '$user'"
for pkg in "$@"; do
  [[ "$pkg" =~ ^[a-z0-9@._+-]+$ ]] || die "bad package name: '$pkg'"
  json="$(curl -fsS --max-time 30 --get --data-urlencode "arg[]=$pkg" \
    https://aur.archlinux.org/rpc/v5/info)" || die "AUR RPC request failed for $pkg"
  jq -e . >/dev/null 2>&1 <<<"$json" || die "AUR RPC answered something that is not JSON for $pkg"
  kind="$(jq -r '.type' <<<"$json")"
  [ "$kind" = multiinfo ] || die "AUR RPC answered '$kind' for $pkg: $(jq -r '.error // empty' <<<"$json")"
  count="$(jq -r '.resultcount' <<<"$json")"
  [[ "$count" =~ ^[0-9]+$ ]] || die "AUR RPC answer for $pkg has no resultcount"
  if [ "$count" = 0 ]; then
    echo "check-names: $pkg is free; the first push creates it"
    continue
  fi
  jq -e --arg p "$pkg" '.results[0].Name == $p' >/dev/null <<<"$json" ||
    die "AUR RPC answered for another package than $pkg"
  owners="$(jq -r '.results[0] | [.Maintainer, (.CoMaintainers // [])[]] | map(select(. != null)) | .[]' <<<"$json")"
  if grep -qixF -- "$user" <<<"$owners"; then
    echo "check-names: $pkg is maintained by $user"
  else
    die "$pkg is held by '${owners:-nobody (orphaned)}', not by $user: refusing to push"
  fi
done
