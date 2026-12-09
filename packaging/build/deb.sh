#!/usr/bin/env bash
# tililix_<ver>_<arch>.deb with cargo-deb: dependencies come from the built binary
# (`$auto`, dpkg-shlibdeps) on the Debian 13 image. Output goes to /dist.
set -euo pipefail
# shellcheck source=packaging/build/common.sh
source "$(dirname "${BASH_SOURCE[0]}")/common.sh"
require_version
out="/dist/$(deb_name "$TILILIX_VERSION")"
SOURCE_DATE_EPOCH="$(source_date_epoch)"
export SOURCE_DATE_EPOCH

rm -f "$out"
build_release
"$ROOT/packaging/build/stage.sh" --dest "$ROOT/.stage/deb" --prefix usr \
  --licdir share/doc/tililix
cd "$ROOT"
cargo deb -p tililix-gtk --no-build --deb-version "$TILILIX_VERSION" \
  --output "$out"
echo "deb.sh: $out"
