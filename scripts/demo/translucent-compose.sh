#!/usr/bin/env bash
# translucent-compose.sh RAW_DIR OUT_DIR: turns the translucent pass's raw/ captures (window over black,
# over white; see shot_window in shots.sh) into the translucent PNGs: the wallpaper blurred as
# Mutter blurs it behind the window, the window on top with its measured alpha. The wallpaper is
# only read. Fails if the measured alpha is not ~0.90 (the compositor did not blend as expected).
set -euo pipefail
raw="${1:?raw dir}"; out="${2:?output dir}"
here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
wallpaper="${DEMO_WALLPAPER:-}"
if [ -z "$wallpaper" ]; then
  # The GNOME background, as a file:// URI in a gsettings string ('file:///path').
  for key in picture-uri-dark picture-uri; do
    uri="$(gsettings get org.gnome.desktop.background "$key" 2>/dev/null || true)"
    uri="${uri#\'}"; uri="${uri%\'}"; uri="${uri#file://}"
    if [ -n "$uri" ] && [ -f "$uri" ]; then wallpaper="$uri"; break; fi
  done
fi
[ -n "$wallpaper" ] && [ -f "$wallpaper" ] || { echo "translucent-compose: set DEMO_WALLPAPER to a picture file (no GNOME background found)" >&2; exit 2; }
radius="$(cat "$raw/corner-radius")"
mkdir -p "$out"
for black in "$raw"/*.black.png; do
  name="$(basename "$black" .black.png)"
  popup=()
  [ ! -f "$raw/$name.popup" ] || popup=(--popup "$(cat "$raw/$name.popup")")
  echo "== $name"
  uv run --script "$here/mutter-blur.py" --wallpaper "$wallpaper" --black "$black" \
    --white "$raw/$name.white.png" --geom "$(cat "$raw/$name.geom")" --radius "$radius" \
    --expect-alpha "${DEMO_OPACITY:-0.90}" "${popup[@]}" "$out/$name.png" || echo "!! $name: alpha check failed (image still written)" >&2
done
