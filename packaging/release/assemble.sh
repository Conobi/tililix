#!/usr/bin/env bash
# Builds the release assets from the per-job artifact directories downloaded by the
# `draft` job (ALL_DIR/dist-<format>-<arch>/): both architectures' deb, rpm and
# tarball, the Flatpak bundle of each architecture (flatpak-<arch>/), the source
# tarball, the two PKGBUILDs and their two .SRCINFO, and ONE SHA256SUMS over all thirteen.
# The PKGBUILD and .SRCINFO checksums must be those of the files attached, none of them
# may keep an @TOKEN@, and the size gate must pass. Any problem is fatal; OUT_DIR must be empty.
# Usage: assemble.sh ALL_DIR OUT_DIR X.Y.Z
set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
# shellcheck source=packaging/build/common.sh
source "$here/../build/common.sh"
all="${1:?usage: assemble.sh ALL_DIR OUT_DIR X.Y.Z}"
out="${2:?usage: assemble.sh ALL_DIR OUT_DIR X.Y.Z}"
TILILIX_VERSION="${3:-}"
require_version
v="$TILILIX_VERSION"

mkdir -p "$out"
[ -z "$(ls -A "$out")" ] || die "$out is not empty"

# The x86_64 tarball, the source and the PKGBUILDs all come from the arch job, so the
# PKGBUILD checksums are those of the files attached.
files=()
pick() { # artifact-directory file-name
  [ -f "$all/$1/$2" ] || die "missing $1/$2"
  cp -- "$all/$1/$2" "$out/"
  files+=("$2")
}
pick dist-deb-x86_64 "$(deb_name "$v" x86_64)"
pick dist-deb-aarch64 "$(deb_name "$v" aarch64)"
pick dist-rpm-x86_64 "$(rpm_name "$v" x86_64)"
pick dist-rpm-aarch64 "$(rpm_name "$v" aarch64)"
pick dist-arch-x86_64 "$(tarball_name "$v" x86_64)"
pick dist-tarball-aarch64 "$(tarball_name "$v" aarch64)"
pick flatpak-x86_64 "$(flatpak_name "$v" x86_64)"
pick flatpak-aarch64 "$(flatpak_name "$v" aarch64)"
pick dist-arch-x86_64 "$(src_name "$v")"
pick dist-arch-x86_64 PKGBUILD-tililix
pick dist-arch-x86_64 PKGBUILD-tililix-bin
pick dist-arch-x86_64 SRCINFO-tililix
pick dist-arch-x86_64 SRCINFO-tililix-bin

for f in "$out"/PKGBUILD-* "$out"/SRCINFO-*; do
  if grep -q '@[A-Za-z0-9_]*@' "$f"; then die "unfilled token in ${f##*/}"; fi
done
src_sum="$(sha256sum "$out/$(src_name "$v")" | cut -d' ' -f1)"
bin_sum="$(sha256sum "$out/$(tarball_name "$v" x86_64)" | cut -d' ' -f1)"
grep -q "$src_sum" "$out/PKGBUILD-tililix" || die "PKGBUILD-tililix does not match the source tarball"
grep -q "$bin_sum" "$out/PKGBUILD-tililix-bin" || die "PKGBUILD-tililix-bin does not match the binary tarball"
grep -q "$src_sum" "$out/SRCINFO-tililix" || die "SRCINFO-tililix does not match the source tarball"
grep -q "$bin_sum" "$out/SRCINFO-tililix-bin" || die "SRCINFO-tililix-bin does not match the binary tarball"

"$here/size-gate.sh" "$out"

(cd "$out" && sha256sum -- "${files[@]}" >SHA256SUMS)
[ "$(wc -l <"$out/SHA256SUMS")" = 13 ] || die "SHA256SUMS does not list thirteen assets"
cat "$out/SHA256SUMS"
