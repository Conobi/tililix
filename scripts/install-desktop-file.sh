#!/usr/bin/env bash
# Installs Tililix's desktop entry and icons for the current user, pointing at
# a binary in this checkout. GNOME Shell drops the notifications of an app whose
# desktop entry it cannot find, so a development build needs this.
# It also installs the example shaders, which Import… opens on.
#
# Usage:
#   scripts/install-desktop-file.sh               # Exec = target/release/tililix
#   scripts/install-desktop-file.sh <binary>      # Exec = <binary>
#   scripts/install-desktop-file.sh --uninstall
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
APP_ID="bi.cono.tililix.Tililix"
DATA_HOME="${XDG_DATA_HOME:-$HOME/.local/share}"
APPS="$DATA_HOME/applications"
ICONS="$DATA_HOME/icons/hicolor"

refresh() {
  if command -v update-desktop-database >/dev/null 2>&1; then
    update-desktop-database -q "$APPS" || true
  fi
  if command -v gtk-update-icon-cache >/dev/null 2>&1; then
    gtk-update-icon-cache -q -t "$ICONS" || true
  fi
}

if [ "${1:-}" = "--uninstall" ]; then
  rm -f "$APPS/$APP_ID.desktop" \
    "$ICONS/scalable/apps/$APP_ID.svg" \
    "$ICONS/symbolic/apps/$APP_ID-symbolic.svg"
  for shader in "$ROOT"/data/shaders/*.glsl; do
    [ -e "$shader" ] || continue
    rm -f "$DATA_HOME/tililix/shaders/$(basename "$shader")"
  done
  rmdir "$DATA_HOME/tililix/shaders" "$DATA_HOME/tililix" 2>/dev/null || true
  refresh
  echo "Removed $APPS/$APP_ID.desktop"
  exit 0
fi

BIN="$(realpath -m "${1:-$ROOT/target/release/tililix}")"
[ -x "$BIN" ] && [ -f "$BIN" ] || {
  echo "install-desktop-file: $BIN is not executable; build it first (cargo build --release)." >&2
  exit 2
}
# Exec= needs quoting for anything else; refuse rather than quote.
[[ "$BIN" =~ ^[A-Za-z0-9._/+-]+$ ]] || {
  echo "install-desktop-file: $BIN has characters a desktop entry would need quoted." >&2
  exit 2
}

mkdir -p "$APPS"
sed -e "s|^Exec=.*|Exec=$BIN|" -e "s|^TryExec=.*|TryExec=$BIN|" \
  "$ROOT/data/$APP_ID.desktop" >"$APPS/$APP_ID.desktop"
install -Dm644 "$ROOT/data/icons/hicolor/scalable/apps/$APP_ID.svg" \
  "$ICONS/scalable/apps/$APP_ID.svg"
install -Dm644 "$ROOT/data/icons/hicolor/symbolic/apps/$APP_ID-symbolic.svg" \
  "$ICONS/symbolic/apps/$APP_ID-symbolic.svg"
EXAMPLES="$DATA_HOME/tililix/shaders"
for shader in "$ROOT"/data/shaders/*.glsl; do
  [ -e "$shader" ] || continue
  install -Dm644 "$shader" "$EXAMPLES/$(basename "$shader")"
done
refresh
echo "Installed $APPS/$APP_ID.desktop (Exec=$BIN) and the example shaders in $EXAMPLES"
