#!/usr/bin/env bash
# Runs the Flathub linter on the manifest, the build tree and the exported repo
# and judges each report (scripts/flatpak-lint-check.py, allow-list in
# lint-expected.txt).
#
# Usage: packaging/flatpak/lint.sh MANIFEST_DIR OUT_DIR   (OUT_DIR from build.sh)
# Environment:
#   FLATPAK_BUILDER_LINT  command line of the linter
#                         (default: flatpak-builder-lint)
set -euo pipefail

app=bi.cono.tililix.Tililix
here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
dir=${1:?usage: lint.sh MANIFEST_DIR OUT_DIR}
out=${2:?usage: lint.sh MANIFEST_DIR OUT_DIR}
read -ra lint <<<"${FLATPAK_BUILDER_LINT:-flatpak-builder-lint}"
check=("$here/../../scripts/flatpak-lint-check.py" --expected "$here/lint-expected.txt")

status=0
judge() { # label, target kind, path
  local label="$1" kind="$2" path="$3" report
  report="$out/lint-$label.json"
  # The linter exits non-zero on findings; the judge decides.
  "${lint[@]}" --exceptions "$kind" "$path" >"$report" || true
  python3 -I "${check[0]}" --label "$label" "${check[@]:1}" <"$report" || status=1
}
judge manifest manifest "$dir/$app.yml"
judge builddir builddir "$out/build"
judge repo repo "$out/repo"
appstreamcli validate --no-net --explain "$out/build/files/share/metainfo/$app.metainfo.xml" || status=1
exit "$status"
