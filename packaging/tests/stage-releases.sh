#!/usr/bin/env bash
# stage.sh nests data/release-notes/<version>.xml into the injected <release>,
# and still writes a bare <release/> for a version without notes.
# Usage: packaging/tests/stage-releases.sh   (needs gettext, ncurses `tic`, python3 + polib or uv)
set -euo pipefail

root="$(git rev-parse --show-toplevel)"
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
export TILILIX_RELEASE_DATE=2026-01-02
fail=0
check() { # description, command...
  local what="$1"; shift
  if "$@"; then echo "ok   $what"; else echo "FAIL $what"; fail=1; fi
}
meta() { echo "$tmp/$1/share/metainfo/bi.cono.tililix.Tililix.metainfo.xml"; }

TILILIX_VERSION=9.9.9 "$root/packaging/build/stage.sh" --dest "$tmp/bare" --prefix . >/dev/null
check "a version without notes gets a bare release" \
  grep -qF '<release version="9.9.9" date="2026-01-02"/>' "$(meta bare)"
check "the document still closes once" test "$(grep -c '</component>' "$(meta bare)")" = 1

TILILIX_VERSION=1.1.0 "$root/packaging/build/stage.sh" --dest "$tmp/notes" --prefix . >/dev/null
check "a version with notes nests the description" \
  grep -qE '<release version="1.1.0" date="2026-01-02">' "$(meta notes)"
check "the notes text is inside the release" \
  awk '/<release /{r=1} r&&/<description>/{d=1} d&&/<\/release>/{ok=1} END{exit !ok}' "$(meta notes)"
check "the staged metainfo validates" appstreamcli validate --no-net "$(meta notes)"
exit "$fail"
