#!/usr/bin/env bash
# Builds an assembled manifest directory (scripts/flatpak-assemble.py) with
# flatpak-builder, offline, and reports wall time and the largest process size.
#
# Usage: packaging/flatpak/build.sh MANIFEST_DIR OUT_DIR VERSION
#   OUT_DIR gets: build/ (the tree), repo/ (OSTree), state/, time.log,
#   tililix-VERSION-ARCH.flatpak, the release asset name; installing it fetches the
#   GNOME runtime from Flathub (--runtime-repo).
# Environment:
#   FLATPAK_BUILDER  command line of the builder (default: flatpak-builder).
# The GNOME SDK and runtime of the manifest must already be installed system-wide, as in
# Flathub's builder image (ghcr.io/flathub-infra/flatpak-github-actions:gnome-<version>).
#   GNU_TIME         GNU time binary (default: /usr/bin/time; optional).
set -euo pipefail

app=bi.cono.tililix.Tililix
dir=${1:?usage: build.sh MANIFEST_DIR OUT_DIR VERSION}
out=${2:?usage: build.sh MANIFEST_DIR OUT_DIR VERSION}
version=${3:?usage: build.sh MANIFEST_DIR OUT_DIR VERSION}
[[ "$version" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || { echo "build.sh: version must be X.Y.Z" >&2; exit 2; }
[ -f "$dir/$app.yml" ] || { echo "build.sh: $dir/$app.yml not found" >&2; exit 2; }
out_time="$out/time.log"
# GNU time gives the largest process size too; without it only the wall time is reported.
gnu_time=${GNU_TIME:-/usr/bin/time}
timed=()
if [ -x "$gnu_time" ]; then timed=("$gnu_time" -v -o "$out_time"); fi
arch=$(uname -m)
mkdir -p "$out"
start=$SECONDS
read -ra builder <<<"${FLATPAK_BUILDER:-flatpak-builder}"

# --sandbox: the build step has no network, as on Flathub. Screenshots are mirrored
# the way Flathub's pipeline does, so the repo lint sees them.
"${timed[@]}" "${builder[@]}" \
  --force-clean --sandbox --disable-rofiles-fuse \
  --mirror-screenshots-url=https://dl.flathub.org/media --compose-url-policy=full \
  --state-dir="$out/state" --repo="$out/repo" \
  "$out/build" "$dir/$app.yml"

# What the install must have produced (and not produced).
files="$out/build/files"
test -x "$files/bin/tililix" || { echo "build.sh: no /app/bin/tililix" >&2; exit 1; }
test -x "$files/libexec/tililix-agent" || { echo "build.sh: no /app/libexec/tililix-agent" >&2; exit 1; }
test -f "$files/share/metainfo/$app.metainfo.xml" || { echo "build.sh: no metainfo" >&2; exit 1; }
test -f "$files/share/licenses/$app/LICENSE" || { echo "build.sh: no licence under share/licenses/$app" >&2; exit 1; }
test -f "$files/share/terminfo/x/xterm-tililix-256color" || { echo "build.sh: no terminfo entry" >&2; exit 1; }
test -f "$files/share/licenses/$app/libcanberra.LGPL" || { echo "build.sh: no libcanberra licence text" >&2; exit 1; }
for leftover in zig tools nautilus-python; do
  if [ -e "$files/$leftover" ] || [ -e "$files/share/$leftover" ]; then
    echo "build.sh: /app/$leftover must not ship" >&2
    exit 1
  fi
done
if readelf -lW "$files/libexec/tililix-agent" | grep -q INTERP; then
  echo "build.sh: the agent is dynamically linked" >&2
  exit 1
fi

flatpak build-bundle --runtime-repo=https://dl.flathub.org/repo/flathub.flatpakrepo \
  "$out/repo" "$out/tililix-$version-$arch.flatpak" "$app" --arch="$arch"

if [ -f "$out_time" ]; then
  wall=$(sed -n 's/.*Elapsed (wall clock) time (h:mm:ss or m:ss): //p' "$out_time")
  rss_kb=$(sed -n 's/.*Maximum resident set size (kbytes): //p' "$out_time")
  summary="Flatpak $arch: wall time $wall; largest single process $((rss_kb / 1024)) MiB (GNU time)"
else
  summary="Flatpak $arch: wall time $((SECONDS - start)) s"
  echo "$summary" >"$out_time"
fi
echo "$summary"
if [ -n "${GITHUB_STEP_SUMMARY:-}" ]; then echo "$summary" >>"$GITHUB_STEP_SUMMARY"; fi
