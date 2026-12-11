#!/usr/bin/env bash
# Builds the install tree every package ships: binary, translated desktop entry,
# metainfo (with this release's <releases> entry), icons, catalogues, compiled
# terminfo and licence notices. The tree is DEST/PREFIX/{bin,share}.
#
# Usage: stage.sh --dest DIR [--prefix usr|.] [--licdir share/doc/tililix]
#                 [--bin PATH] [--strip] [--dev]
# Needs TILILIX_VERSION (X.Y.Z) and a release date (see common.sh), except with
# --dev (the Nix build of an untagged tree): no <releases> entry is written.
# Without --bin the binary is not installed (the caller's tool places it).
set -euo pipefail
# shellcheck source=packaging/build/common.sh
source "$(dirname "${BASH_SOURCE[0]}")/common.sh"

dest="" prefix="usr" licdir="share/doc/tililix" bin="" strip=0 dev=0
while [ $# -gt 0 ]; do
  case "$1" in
    --dest) dest="$2"; shift 2 ;;
    --prefix) prefix="$2"; shift 2 ;;
    --licdir) licdir="$2"; shift 2 ;;
    --bin) bin="$2"; shift 2 ;;
    --strip) strip=1; shift ;;
    --dev) dev=1; shift ;;
    *) die "unknown argument: $1" ;;
  esac
done
[ -n "$dest" ] || die "--dest is required"
if [ "$dev" = 1 ]; then
  version="" date_str="" epoch=0
else
  require_version
  version="$TILILIX_VERSION"
  date_str="$(release_date)"
  epoch="$(source_date_epoch)"
fi

root="$dest/$prefix"
rm -rf "$root"
mkdir -p "$root"

if [ -n "$bin" ]; then
  install -Dm755 "$bin" "$root/bin/tililix"
  if [ "$strip" = 1 ]; then strip --strip-unneeded "$root/bin/tililix"; fi
fi

# Catalogues and the translated desktop entry (needs gettext; polib via uv or python3).
if command -v uv >/dev/null 2>&1; then mo=(uv run --script); else mo=(python3); fi
scratch="$(mktemp -d)"
trap 'rm -rf "$scratch"' EXIT
"${mo[@]}" "$ROOT/scripts/i18n/build-mo.py" \
  --dest "$root/share/locale" --desktop "$scratch/$APP_ID.desktop"
install -Dm644 "$scratch/$APP_ID.desktop" "$root/share/applications/$APP_ID.desktop"

# GNOME Files extension (loaded by nautilus-python when it is installed).
install -Dm644 "$ROOT/data/nautilus/tililix.py" "$root/share/nautilus-python/extensions/tililix.py"

# Icons.
for icon in scalable/apps/$APP_ID.svg symbolic/apps/$APP_ID-symbolic.svg; do
  install -Dm644 "$ROOT/data/icons/hicolor/$icon" "$root/share/icons/hicolor/$icon"
done

# Metainfo: the committed file has no <releases>; add this release, with the
# user-facing notes from data/release-notes/<version>.xml when that file exists.
meta_src="$ROOT/data/$APP_ID.metainfo.xml"
if grep -q '<releases' "$meta_src"; then die "$meta_src already has <releases>"; fi
mkdir -p "$root/share/metainfo"
meta_out="$root/share/metainfo/$APP_ID.metainfo.xml"
if [ "$dev" = 1 ]; then
  cp "$meta_src" "$meta_out"
else
  notes="$ROOT/data/release-notes/$version.xml"
  {
    sed '/<\/component>/,$d' "$meta_src"
    printf '  <releases>\n'
    if [ -f "$notes" ]; then
      printf '    <release version="%s" date="%s">\n' "$version" "$date_str"
      sed 's/^/      /' "$notes"
      printf '    </release>\n'
    else
      printf '    <release version="%s" date="%s"/>\n' "$version" "$date_str"
    fi
    printf '  </releases>\n</component>\n'
  } >"$meta_out"
fi
chmod 644 "$meta_out"

# Terminfo, compiled with extended capabilities.
tic -x -o "$root/share/terminfo" "$ROOT/packaging/terminfo/xterm-tililix-256color.terminfo"
[ -f "$root/share/terminfo/x/xterm-tililix-256color" ] ||
  die "tic did not write share/terminfo/x/xterm-tililix-256color"

# Notices.
install -Dm644 "$ROOT/LICENSE" "$root/$licdir/LICENSE"
install -Dm644 "$ROOT/THIRD-PARTY-NOTICES" "$root/$licdir/THIRD-PARTY-NOTICES"
mkdir -p "$root/$licdir/fonts"
cp -R "$ROOT/crates/tililix-render/fonts/LICENSES" "$root/$licdir/fonts/LICENSES"
find "$root/$licdir" -type d -exec chmod 755 {} +
find "$root/$licdir" -type f -exec chmod 644 {} +

# Validation (skipped with a note where the tool is missing).
check() {
  local tool="$1"
  shift
  if command -v "$tool" >/dev/null 2>&1; then
    "$tool" "$@" || die "$tool failed"
  else
    echo "stage.sh: $tool not found, skipped" >&2
  fi
}
check desktop-file-validate "$root/share/applications/$APP_ID.desktop"
check appstreamcli validate --no-net "$root/share/metainfo/$APP_ID.metainfo.xml"

# Repeatable timestamps for the archives built from the tree.
if [ "$dev" = 0 ]; then find "$dest" -exec touch -h -d "@$epoch" {} +; fi
echo "stage.sh: staged $root"
