#!/usr/bin/env bash
# tililix-<ver>-1.x86_64.rpm with cargo-generate-rpm: auto-req reads the stripped
# binary on the Fedora 43 image (rpm's find-requires), so the requires are real
# sonames. The asset list is generated from the staged tree. Output goes to /dist.
set -euo pipefail
# shellcheck source=packaging/build/common.sh
source "$(dirname "${BASH_SOURCE[0]}")/common.sh"
require_version
SOURCE_DATE_EPOCH="$(source_date_epoch)"
export SOURCE_DATE_EPOCH
stage="$ROOT/.stage/rpm"

rm -f "/dist/tililix-$TILILIX_VERSION-1.x86_64.rpm"
build_release
"$ROOT/packaging/build/stage.sh" --dest "$stage" --prefix usr \
  --licdir share/licenses/tililix --bin "$(target_dir)/release/tililix" --strip

assets="assets = ["
while IFS= read -r -d '' file; do
  rel="${file#"$stage"}"
  mode="$(stat -c %a "$file")"
  assets+=$'\n'"  { source = \"$file\", dest = \"$rel\", mode = \"0$mode\" },"
done < <(find "$stage" -type f -print0 | sort -z)
assets+=$'\n]'

cd "$ROOT"
cargo generate-rpm -p crates/tililix-gtk \
  --set-metadata "version = \"$TILILIX_VERSION\"
$assets" \
  --output "/dist/tililix-$TILILIX_VERSION-1.x86_64.rpm"
echo "rpm.sh: /dist/tililix-$TILILIX_VERSION-1.x86_64.rpm"
