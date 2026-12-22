#!/usr/bin/env bash
# Tests .github/scripts/changed-code.sh in a throwaway repository.
set -euo pipefail

script="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)/.github/scripts/changed-code.sh"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
g() { git -C "$work" -c core.hooksPath=/dev/null -c user.name=t -c user.email=t@example.org "$@"; }

g init -q
mkdir -p "$work/po/sub" "$work/src"
for f in po/fr.po po/pt_BR.po po/tililix.pot po/languages.toml src/a.rs; do echo one > "$work/$f"; done
g add -A
g commit -qm base
base="$(g rev-parse HEAD)"
failed=0

# check NAME EXPECTED COMMAND…: runs COMMAND in the repository, commits, compares, resets.
check() {
  local name="$1" want="$2" got
  shift 2
  (cd "$work" && "$@")
  g add -A
  g commit -qm change --allow-empty
  got="$(cd "$work" && "$script" "$base")"
  if [ "$got" != "$want" ]; then
    echo "FAIL $name: got $got, want $want" >&2
    failed=1
  fi
  g reset -q --hard "$base"
}

check "one po" false sh -c 'echo two > po/fr.po'
check "two pos" false sh -c 'echo two > po/fr.po; echo two > po/pt_BR.po'
check "po and source" true sh -c 'echo two > po/fr.po; echo two > src/a.rs'
check "template" true sh -c 'echo two > po/tililix.pot'
check "languages.toml" true sh -c 'echo two > po/languages.toml'
check "new po" true sh -c 'echo two > po/de.po'
check "deleted po" true rm po/fr.po
check "renamed po" true mv po/fr.po po/de.po
check "po made a symlink" true sh -c 'ln -sf ../src/a.rs po/fr.po'
check "po made executable" true chmod +x po/fr.po
check "nested po" true sh -c 'echo two > po/sub/fr.po'
check "newline in the name" true sh -c 'printf two > "po/fr.po
x.po"'
check "no change" true true
[ "$(cd "$work" && "$script" 0000000000000000000000000000000000000000)" = true ] || { echo "FAIL unknown base" >&2; failed=1; }
[ "$(cd "$work" && "$script")" = true ] || { echo "FAIL no base" >&2; failed=1; }
[ "$failed" = 0 ] && echo "changed-code: all cases pass"
exit "$failed"
