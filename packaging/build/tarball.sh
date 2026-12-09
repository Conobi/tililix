#!/usr/bin/env bash
# tililix-<ver>-<arch>-linux.tar.zst: relocatable tree (bin/ and share/ side by
# side; the binary finds share/locale from its own path). Built on the Debian 13
# image, so it runs on any glibc at least that new. Output goes to /dist.
set -euo pipefail
# shellcheck source=packaging/build/common.sh
source "$(dirname "${BASH_SOURCE[0]}")/common.sh"
require_version
name="$(tarball_name "$TILILIX_VERSION")"
name="${name%.tar.zst}"
stage="$ROOT/.stage/tarball"

rm -f "/dist/$name.tar.zst"
build_release
"$ROOT/packaging/build/stage.sh" --dest "$stage/$name" --prefix . \
  --licdir share/doc/tililix --bin "$(target_dir)/release/tililix" --strip
tar -C "$stage" --sort=name --mtime="@$(source_date_epoch)" \
  --owner=0 --group=0 --numeric-owner -cf - "$name" |
  zstd -19 -T0 -q -f -o "/dist/$name.tar.zst.part"
mv "/dist/$name.tar.zst.part" "/dist/$name.tar.zst"
echo "tarball.sh: /dist/$name.tar.zst"
