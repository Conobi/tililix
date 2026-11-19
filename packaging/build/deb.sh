#!/usr/bin/env bash
# tililix_<ver>_amd64.deb with cargo-deb: dependencies come from the built binary
# (`$auto`, dpkg-shlibdeps) on the Debian 13 image. Output goes to /dist.
set -euo pipefail
# shellcheck source=packaging/build/common.sh
source "$(dirname "${BASH_SOURCE[0]}")/common.sh"
require_version
SOURCE_DATE_EPOCH="$(source_date_epoch)"
export SOURCE_DATE_EPOCH

rm -f "/dist/tililix_${TILILIX_VERSION}_amd64.deb"
build_release
"$ROOT/packaging/build/stage.sh" --dest "$ROOT/.stage/deb" --prefix usr \
  --licdir share/doc/tililix
cd "$ROOT"
cargo deb -p tililix-gtk --no-build --deb-version "$TILILIX_VERSION" \
  --output "/dist/tililix_${TILILIX_VERSION}_amd64.deb"
echo "deb.sh: /dist/tililix_${TILILIX_VERSION}_amd64.deb"
