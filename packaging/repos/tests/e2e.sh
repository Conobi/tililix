#!/usr/bin/env bash
# End to end, on this machine: build 1.0.0 from nothing, build 1.1.0 from the first tree served over HTTP,
# then install and upgrade from the second in debian:13 and fedora:43, and check that a tampered tree is refused.
# Needs podman or docker, network for the distro package managers, and the builder image (built on demand).
#
#   tests/e2e.sh [IMAGE...]      default images: debian:13 fedora:43
set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
images=("$@")
[ "${#images[@]}" -gt 0 ] || images=(docker.io/library/debian:13 docker.io/library/fedora:43)
work="$(mktemp -d /tmp/tililix-e2e.XXXXXX)"
server_pid=""
cleanup() { [ -z "$server_pid" ] || kill "$server_pid" 2>/dev/null || true; rm -rf "$work"; }
trap cleanup EXIT
builder() { "$here/run-builder.sh" "$@"; }

serve() {
  # exec: the coproc pid is the server itself, so stop() and cleanup() kill it, not a wrapper shell
  # that would leave the server holding stdout open.
  coproc SERVER { exec python3 -u "$here/tests/serve.py" "$1"; }
  # shellcheck disable=SC2153 # SERVER_PID is set by coproc
  server_pid="$SERVER_PID"
  read -r _ port <&"${SERVER[0]}"
  base="http://127.0.0.1:$port"
}
stop() { kill "$server_pid"; wait "$server_pid" 2>/dev/null || true; server_pid=""; }
publish() { # VERSION BASE OUT [extra -e flags]
  local version="$1" url="$2" out="$3"
  shift 3
  builder -v "$work/k:/secrets:ro" -v "$work/a-$version:/assets:ro" -v "$out:/out" \
    -e TILILIX_VERSION="$version" -e TILILIX_PRIMARY_FPR="$fpr" -e TILILIX_BASE_URL="$url" \
    -e TILILIX_PUBKEY=/secrets/pub.asc "$@" -- sh /repo/build-tree.sh
}

mkdir -p "$work/out1" "$work/out2"
export CHECK_KEY="$work/k/pub.asc"
fpr="$(builder -v "$work:/w" -- sh /repo/tests/make-test-key.sh /w/k)"
for v in 1.0.0 1.1.0; do builder -v "$work:/w" -- sh /repo/tests/make-fake-packages.sh "$v" "/w/a-$v" > /dev/null; done

publish 1.0.0 file:///nonexistent "$work/out1" -e TILILIX_ALLOW_EMPTY=1
serve "$work/out1"
publish 1.1.0 "$base" "$work/out2"
stop

serve "$work/out2"
for image in "${images[@]}"; do
  case "$image" in
    *fedora*) prev="$work/a-1.0.0/tililix-1.0.0-1.x86_64.rpm" ;;
    *) prev="$work/a-1.0.0/tililix_1.0.0_amd64.deb" ;;
  esac
  "$here/check-install.sh" "$image" "$base" 1.1.0 "$prev"
done
stop

echo "== a tampered tree must be refused"
cp -r "$work/out2" "$work/bad"
chmod -R u+w "$work/bad"
printf 'x' >> "$work/bad/deb/dists/stable/main/binary-amd64/Packages.xz"
printf 'x' >> "$work/bad/rpm/x86_64/repodata/repomd.xml"
serve "$work/bad"
for image in "${images[@]}"; do
  if "$here/check-install.sh" "$image" "$base" 1.1.0 > "$work/tamper.log" 2>&1; then
    echo "e2e.sh: a tampered tree was accepted on $image" >&2
    exit 1
  fi
done
stop
echo "e2e.sh: ok"
