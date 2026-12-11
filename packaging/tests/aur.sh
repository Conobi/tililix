#!/usr/bin/env bash
# Offline checks of the AUR publishing scripts: the pinned host keys, the name-ownership
# guard (a fake `curl` serves canned AUR RPC answers) and the push (local bare repositories).
# Usage: packaging/tests/aur.sh   (needs git, jq, ssh-keygen)
set -euo pipefail

root="$(git rev-parse --show-toplevel)"
aur="$root/packaging/aur"
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
fail=0
ok() { echo "ok   $1"; }
bad() { echo "FAIL $1"; fail=1; }
# eq NAME GOT WANT: compares two strings.
eq() { if [ "$2" = "$3" ]; then ok "$1"; else bad "$1: got '$2', wanted '$3'"; fi; }
# expect NAME EXPECTED_STATUS COMMAND...: runs the command, compares its exit status.
expect() {
  local name="$1" want="$2" status=0
  shift 2
  "$@" >"$tmp/out" 2>&1 || status=$?
  if [ "$(( status == 0 ? 0 : 1 ))" = "$want" ]; then ok "$name"; else bad "$name (status $status): $(head -c 300 "$tmp/out")"; fi
}

# 1. Host keys: the three fingerprints published on aur.archlinux.org, nothing else.
want=$'SHA256:5s5cIyReIfNNVGRFdDbe3hdYiI5OelHGpw2rOUud3Q8\nSHA256:RFzBCUItH9LZS0cKB5UE6ceAYhBD5C8GeOBip8Z11+4\nSHA256:uTa/0PndEgPZTf76e1DFqXKJEXKsn7m9ivhLQtzGOCI'
got="$(ssh-keygen -lf "$aur/known_hosts" -E sha256 | awk '{print $2}' | sort)"
if [ "$got" = "$want" ] && ! grep -v '^aur.archlinux.org ' "$aur/known_hosts" | grep -q .; then
  ok "known_hosts holds exactly the published fingerprints"
else
  bad "known_hosts differs from the published fingerprints: $got"
fi

# 2. Name guard, with a fake curl.
mkdir "$tmp/bin"
cat >"$tmp/bin/curl" <<'SH'
#!/bin/sh
[ -z "${FIXTURE_FAIL:-}" ] || exit 22
cat "$FIXTURE"
SH
chmod +x "$tmp/bin/curl"
rpc() { printf '%s' "$2" >"$tmp/$1.json"; }
rpc free '{"resultcount":0,"results":[],"type":"multiinfo","version":5}'
rpc ours '{"resultcount":1,"results":[{"Name":"tililix","Maintainer":"Owner","CoMaintainers":[]}],"type":"multiinfo","version":5}'
rpc co '{"resultcount":1,"results":[{"Name":"tililix","Maintainer":"Other","CoMaintainers":["owner"]}],"type":"multiinfo","version":5}'
rpc theirs '{"resultcount":1,"results":[{"Name":"tililix","Maintainer":"Other"}],"type":"multiinfo","version":5}'
rpc orphan '{"resultcount":1,"results":[{"Name":"tililix","Maintainer":null}],"type":"multiinfo","version":5}'
rpc err '{"type":"error","error":"Rate limit reached","resultcount":0,"results":[]}'
check() { PATH="$tmp/bin:$PATH" FIXTURE="$tmp/$1.json" "$aur/check-names.sh" "${@:2}"; }
expect "a free name passes" 0 check free owner tililix tililix-bin
expect "our own package passes (case-insensitive)" 0 check ours owner tililix
expect "a co-maintained package passes" 0 check co owner tililix
expect "someone else's package fails" 1 check theirs owner tililix
expect "an orphaned package fails" 1 check orphan owner tililix
expect "an RPC error fails" 1 check err owner tililix
rpc garbage 'not json at all'
rpc nocount '{"type":"multiinfo","results":[{"Name":"x","Maintainer":"Owner"}]}'
rpc other '{"resultcount":1,"results":[{"Name":"someone-else","Maintainer":"Owner"}],"type":"multiinfo","version":5}'
expect "a curl failure fails" 1 env FIXTURE_FAIL=1 PATH="$tmp/bin:$PATH" "$aur/check-names.sh" owner tililix
expect "a non-JSON answer fails" 1 check garbage owner tililix
expect "an answer without resultcount fails" 1 check nocount owner tililix
expect "an answer for another package name fails" 1 check other owner tililix
expect "a bad user name fails" 1 check free 'ow ner' tililix

# 3. Push, against bare repositories standing in for aur.archlinux.org.
remote="$tmp/remote"
mkdir "$remote" "$tmp/assets"
for p in tililix tililix-bin; do git init -q --bare -b master "$remote/$p.git"; done
mk_assets() { # version
  for p in tililix tililix-bin; do
    printf 'pkgname=%s\npkgver=%s\n' "$p" "$1" >"$tmp/assets/PKGBUILD-$p"
    printf 'pkgbase = %s\n\tpkgver = %s\n' "$p" "$1" >"$tmp/assets/SRCINFO-$p"
  done
}
push() { AUR_REMOTE_BASE="$remote" AUR_SSH_KEY_FILE=/dev/null AUR_KNOWN_HOSTS="$aur/known_hosts" "$aur/push.sh" "$@"; }
count() { git -C "$remote/$1.git" rev-list --count master; }
mk_assets 1.1.0
expect "first push creates the package" 0 push tililix "$tmp/assets" v1.1.0
eq "one commit after the first push" "$(count tililix)" 1
expect "the same release pushes nothing" 0 push tililix "$tmp/assets" v1.1.0
eq "a no-change push makes no commit" "$(count tililix)" 1
mk_assets 1.1.1
expect "a new version pushes" 0 push tililix "$tmp/assets" v1.1.1
eq "a new version makes a second commit" "$(count tililix)" 2
eq "the repository holds PKGBUILD, .SRCINFO and LICENSE only" \
  "$(git -C "$remote/tililix.git" ls-tree --name-only master | paste -sd, -)" ".SRCINFO,LICENSE,PKGBUILD"
eq "the pushed LICENSE is the packaged one" \
  "$(git -C "$remote/tililix.git" show master:LICENSE | sha256sum)" "$(sha256sum <"$aur/LICENSE")"
expect "an unchanged release and LICENSE push nothing" 0 push tililix "$tmp/assets" v1.1.1
eq "no commit for an unchanged LICENSE" "$(count tililix)" 2
expect "a tag that does not match the files fails" 1 push tililix "$tmp/assets" v1.2.0
expect "a malformed tag fails" 1 push tililix "$tmp/assets" 1.1.1
expect "an unknown package fails" 1 push evil "$tmp/assets" v1.1.1
printf 'pkgname=tililix\npkgver=1.1.1\nsha256sums=(@SHA256@)\n' >"$tmp/assets/PKGBUILD-tililix"
expect "an unfilled token fails" 1 push tililix "$tmp/assets" v1.1.1
mk_assets 1.1.1
printf 'pkgbase = tililix\n\tpkgver = 1.1.1\n\tsource = @BASE_URL@/x\n' >"$tmp/assets/SRCINFO-tililix"
expect "an unfilled token in .SRCINFO fails" 1 push tililix "$tmp/assets" v1.1.1
exit "$fail"
