#!/usr/bin/env bash
# Installs Tililix's desktop entry and icons for the current user, pointing at
# a binary in this checkout. GNOME Shell drops the notifications of an app whose
# desktop entry it cannot find, so a development build needs this.
# The desktop entry is the translated one (build-mo.py --desktop), which needs
# msgfmt and uv. No catalogue is installed: a cargo-built binary reads its own
# from the build dir, and a copy next to it would shadow them.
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

for tool in msgfmt uv; do
  command -v "$tool" >/dev/null 2>&1 || {
    echo "install-desktop-file: $tool not found; the translated desktop entry needs gettext (msgfmt) and uv." >&2
    exit 2
  }
done
WORK="$(mktemp -d)"
trap 'rm -rf "$WORK"' EXIT
uv run --script "$ROOT/scripts/i18n/build-mo.py" --desktop "$WORK/$APP_ID.desktop"

mkdir -p "$APPS"
sed -e "s|^Exec=.*|Exec=$BIN|" -e "s|^TryExec=.*|TryExec=$BIN|" \
  "$WORK/$APP_ID.desktop" >"$APPS/$APP_ID.desktop"
install -Dm644 "$ROOT/data/icons/hicolor/scalable/apps/$APP_ID.svg" \
  "$ICONS/scalable/apps/$APP_ID.svg"
install -Dm644 "$ROOT/data/icons/hicolor/symbolic/apps/$APP_ID-symbolic.svg" \
  "$ICONS/symbolic/apps/$APP_ID-symbolic.svg"
refresh
echo "Installed $APPS/$APP_ID.desktop (Exec=$BIN, translated)"
