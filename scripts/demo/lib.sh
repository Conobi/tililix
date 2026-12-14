# shellcheck shell=bash
# Helpers for scripts/demo/session.sh. Coordinates: "logical" px are GTK's, "device" px are the
# screen's (logical × DEMO_SCALE); xdotool works in device px.

# Menu offsets in logical px from the right-click menu's top-left (measured in calibration).
DOT_X0=85          # centre of the first context-colour dot
DOT_DX=20          # distance between neighbouring dots
DOT_Y=41          # centre of the first dot row
DOT_Y2=61         # centre of the second dot row
DOT_PER_ROW=7      # dots per row (CONTEXT_SEEDS order, Red = 0)
ROW_X=110         # any x inside a menu row
PROFILE_ROW_Y=167  # the "Profile" submenu row
CLOSE_ROW_Y=321    # the "Close Pane" row
GRUVBOX_ROW_Y=75   # the "Gruvbox" row once the Profile submenu is shown

# Pane centres, in percent of the window; the tab bar's second tab, logical px from the window's top-left.
# FY targets the pane's header strip, which appears on hover: btop grabs the mouse, so only
# the header's menu opens over it.
BTOP_FX=50; BTOP_FY=54
BAT_FX=75; BAT_FY=22        # the bat pane (top right), body
DROP_FX=88; DROP_FY=28      # right-edge drop zone of the top row's pane
PARK_FX=40; PARK_FY=43      # empty strip of the top row, under the text
TAB1_X=242         # centre of the first tab chip
TAB2_X=462         # centre of the second tab chip
TAB_Y=29

die() { echo "demo: $*" >&2; import -window root "$DEMO_TMP/fail.png" 2>/dev/null || true; exit 1; }
tx() { "$TILILIX_BIN" "$@"; }
px() { echo $(( $1 * DEMO_SCALE )); }

# tab_point N: device px of the centre of tab N (1 or 2, measured on takes).
tab_point() {
  local x="$TAB2_X"
  [ "$1" = 1 ] && x="$TAB1_X"
  echo $(( WIN_X + x * DEMO_SCALE )) $(( WIN_Y + TAB_Y * DEMO_SCALE ))
}

# pane_point FX FY: prints the device px of the point at fractions FX, FY (in percent) of the
# Tililix window, so pane targets survive a scale change.
pane_point() {
  echo $(( WIN_X + WIN_W * $1 / 100 )) $(( WIN_Y + WIN_H * $2 / 100 ))
}

# glide X Y [STEPS]: moves the pointer to device px (X, Y) in STEPS (default 20, ~0.3 s) eased
# steps: a motion, not a jump.
glide() {
  local x0 y0 i n="${3:-20}" t
  read -r x0 y0 < <(xdotool getmouselocation | sed -E 's/^x:([0-9]+) y:([0-9]+).*/\1 \2/')
  for i in $(seq 1 "$n"); do
    t=$(( i * i * (3 * n - 2 * i) * 1000 / (n * n * n) ))   # smoothstep, per mille
    xdotool mousemove $(( x0 + ($1 - x0) * t / 1000 )) $(( y0 + ($2 - y0) * t / 1000 ))
    sleep 0.015
  done
}

# park: moves the pointer to an empty strip of the window, away from text and the tab bar.
park() { glide $(pane_point "$PARK_FX" "$PARK_FY") 30; }

mapped_windows() { xdotool search --onlyvisible --name '' 2>/dev/null | sort || true; }

# window_origin ID: prints the window's top-left in device px.
window_origin() {
  xdotool getwindowgeometry --shell "$1" | awk -F= '/^X=/{x=$2} /^Y=/{y=$2} END{print x, y}'
}

# wait_for_window: waits (≤10 s) for Tililix's window, centres it, sets WIN_ID/X/Y/W/H.
wait_for_window() {
  local _
  for _ in $(seq 1 100); do
    WIN_ID="$(xdotool search --onlyvisible --class tililix 2>/dev/null | head -n 1 || true)"
    [ -n "$WIN_ID" ] && break
    sleep 0.1
  done
  [ -n "$WIN_ID" ] || die "no Tililix window after 10 s (see $DEMO_TMP/tililix.log)"
  xdotool windowsize "$WIN_ID" $(( WIN_LW * DEMO_SCALE )) $(( WIN_LH * DEMO_SCALE ))
  sleep 0.5
  read -r WIN_W WIN_H < <(xdotool getwindowgeometry --shell "$WIN_ID" \
    | awk -F= '/^WIDTH=/{w=$2} /^HEIGHT=/{h=$2} END{print w, h}')
  xdotool windowmove "$WIN_ID" $(( (SCREEN_W - WIN_W) / 2 )) $(( (SCREEN_H - WIN_H) / 2 ))
  sleep 0.3
  read -r WIN_X WIN_Y < <(window_origin "$WIN_ID")
  printf '%s %s %s %s\n' "$WIN_X" "$WIN_Y" "$WIN_W" "$WIN_H" >"$DEMO_TMP/window.geom"
}

# open_menu X Y: right-clicks at device px (X, Y) and sets MENU_ID/MENU_X/MENU_Y. Aborts the
# run when no menu maps within 8 s, rather than recording a broken take.
open_menu() {
  local before _ h id
  before="$(mapped_windows)"
  glide "$1" "$2"
  sleep 0.5   # the header strip fades in on hover
  xdotool click 3
  # A hover tooltip can map before or beside the menu: wait for a new window of menu height and
  # take the tallest one.
  MENU_ID=""
  for _ in $(seq 1 80); do
    h="" id=""
    read -r h id < <(comm -13 <(printf '%s\n' "$before") <(mapped_windows) | while read -r w; do
      xdotool getwindowgeometry --shell "$w" | awk -F= -v id="$w" '/^HEIGHT=/{print $2, id}'
    done | sort -n | tail -n 1) || true
    if [ -n "$h" ] && [ "$h" -gt $(( 100 * DEMO_SCALE )) ]; then MENU_ID="$id"; break; fi
    sleep 0.1
  done
  sleep 0.2
  [ -n "$MENU_ID" ] || die "no menu opened at $1,$2"
  read -r MENU_X MENU_Y < <(window_origin "$MENU_ID")
}

# menu_click DX DY: glides to logical offset (DX, DY) from the open menu's top-left and clicks.
menu_click() {
  read -r MENU_X MENU_Y < <(window_origin "$MENU_ID")
  glide $(( MENU_X + $(px "$1") )) $(( MENU_Y + $(px "$2") ))
  sleep 0.15
  xdotool click 1
}

# close_menu: Escape when the menu is still mapped (a dot click may leave it open).
close_menu() {
  if mapped_windows | grep -qx "$MENU_ID"; then xdotool key Escape; fi
  sleep 0.2
}

# dot_click N: clicks the Nth colour dot (0-based, CONTEXT_SEEDS order) of the open menu.
dot_click() {
  menu_click $(( DOT_X0 + DOT_DX * ($1 % DOT_PER_ROW) )) $(( $1 < DOT_PER_ROW ? DOT_Y : DOT_Y2 ))
}

# switch_profile FX FY ROW_Y: Profile ▸ submenu of the pane at (FX, FY), then the row at ROW_Y.
switch_profile() {
  open_menu $(pane_point "$1" "$2")
  menu_click "$ROW_X" "$PROFILE_ROW_Y"
  sleep 0.5
  menu_click "$ROW_X" "$3"
}

# pane_count: number of panes in every window, from the CLI's JSON (unstable in v1; demo only).
pane_count() { tx list --json | jq '[.windows[].tabs[].panes[]] | length'; }

# build_scene: main (top left) | bat of the README on rose-pine-dawn (top right) over btop (bottom),
# plus the `production` tab.
build_scene() {
  local _
  MAIN="$(tx list --json | jq -r '.windows[0].tabs[0].panes[0].pane')"
  BTOP="$(tx split down --pane "$MAIN" --profile 'Tokyo Night' -- btop)"
  # The README in less: --theme=ansi follows the profile's palette, --paging=always pages even
  # though the pane is a tty. The pane is closed on camera; the shell fallback is for safety.
  # OSC 2 names the pane: without it the header shows the spawned `bash`.
  BAT_CMD='printf "\033]2;README.md\007"; bat --theme=ansi --paging=always README.md; cd; exec bash'
  BAT="$(tx split right --pane "$MAIN" --cwd "$DEMO_REPO" --profile 'Rose Pine Dawn' -- bash -c "$BAT_CMD")"
  mkfifo "$DEMO_TMP/migrate.fifo"
  tx tab --pane "$MAIN" --profile 'Tokyo Night' --title production -- bash "$DEMO_DIR/migrate.sh" >/dev/null
  tx rename --pane "$MAIN" main
  tx focus --pane "$MAIN" --tab 1
  for _ in $(seq 1 50); do [ "$(pane_count)" = 4 ] && break; sleep 0.1; done
  [ "$(pane_count)" = 4 ] || die "expected 4 panes, got $(pane_count)"
  sleep "${SHADER_SETTLE:-3}"   # shaders link
}

# assert_on_gpu PID: fails the run unless the process holds a DRM render node (no software GL).
assert_on_gpu() {
  ls -l "/proc/$1/fd" 2>/dev/null | grep -q '/dev/dri/renderD' || die "Tililix is not on the GPU"
}

# colour_scene: the red `production` tab, the only context colour; then parks the pointer.
colour_scene() {
  set_tab_colour 0
  assert_tab_red
  tx focus --pane "$MAIN"
  park
}

# set_tab_colour N: gives the `production` tab the Nth colour dot (tab menu, same dot rows).
set_tab_colour() {
  local _
  open_menu $(tab_point 2)
  [ -z "${DEMO_DEBUG:-}" ] || { echo "demo: tab menu $MENU_ID at $MENU_X,$MENU_Y"; shoot tabmenu-open; }
  dot_click "$1"
  [ -z "${DEMO_DEBUG:-}" ] || shoot tabmenu-clicked
  # The tab's tooltip opens beside the menu and can swallow the first click (the dot only shows
  # its hover): click it again, off camera, until the chip turns red.
  for _ in 1 2; do
    sleep 0.3
    tab_is_red && break
    xdotool click 1
  done
  close_menu
}

# tab_is_red: whether the `production` tab chip shows red pixels (its context dot).
tab_is_red() {
  local x y reds
  read -r x y < <(tab_point 2)
  import -window root -crop "$(( 220 * DEMO_SCALE ))x$(( 24 * DEMO_SCALE ))+$(( x - 110 * DEMO_SCALE ))+$(( y - 12 * DEMO_SCALE ))" \
    "$DEMO_TMP/tab-chip.png"
  reds="$(magick "$DEMO_TMP/tab-chip.png" -fx 'r > 0.6 && g < 0.45 && b < 0.45' -format '%[fx:int(mean * w * h)]' info:)"
  [ "$reds" -ge 6 ]
}

# assert_tab_red: dies unless the tab turned red, so a missed click never yields a take without it.
assert_tab_red() { tab_is_red || die "the production tab did not turn red (see tab-chip.png)"; }

# migrate_go: releases migrate.sh (bounded: never blocks the run for long).
migrate_go() { timeout 5 sh -c 'echo go >"$1"' _ "$DEMO_TMP/migrate.fifo" || die "migrate tab did not read its FIFO"; }

# record_start FPS / record_stop: whole-screen x11grab into $DEMO_TMP/raw.mkv, near-lossless.
record_start() {
  ffmpeg -nostdin -loglevel error -y -f x11grab -draw_mouse 1 -framerate "$1" \
    -video_size "${SCREEN_W}x${SCREEN_H}" -i "$DISPLAY" \
    -c:v libx264rgb -preset ultrafast -crf 4 "$DEMO_TMP/raw.mkv" &
  REC_PID=$!
  sleep 0.5
}
record_stop() { kill -INT "$REC_PID"; wait "$REC_PID" || true; }

# capture_mask: builds $DEMO_TMP/alpha.png and shadow.png, both the size of the window plus a
# MARGIN px border, from two stills of the idle window over black then over white: the white
# background shows through the corners' antialiasing, so alpha = 1 - (white - black). Only the
# corner squares are trusted (the interior is forced opaque): panes animate between the stills.
capture_mask() {
  local r=$(( 24 * DEMO_SCALE )) m=$(( MARGIN * DEMO_SCALE )) cw ch
  xdotool mousemove 5 5
  sleep 0.5
  import -window root "$DEMO_TMP/on-black.png"
  xdotool windowlower "$BG_BLACK_ID"
  sleep 0.5
  import -window root "$DEMO_TMP/on-white.png"
  xdotool windowraise "$BG_BLACK_ID"; xdotool windowraise "$WIN_ID"
  cw=$(( WIN_W + 2 * m )); ch=$(( WIN_H + 2 * m ))
  # The stills only give the corner radius: the window's first opaque pixel on its top row (the
  # header bar there is static). A measured mask would carry the panes' frame-to-frame changes
  # between the two stills and show as faint squares, so the shape is drawn, antialiased.
  # txt: lines read "x,y: (v)  #VV  gray(v)"; white-minus-black under 40/255 = mostly opaque.
  r="$(magick "$DEMO_TMP/on-white.png" "$DEMO_TMP/on-black.png" -compose Difference -composite \
    -crop "$(( WIN_W / 4 ))x1+${WIN_X}+${WIN_Y}" +repage -colorspace Gray -depth 8 txt:- \
    | awk -F'[,:() ]+' 'NR > 1 && $3 + 0 < 40 && !r { r = $1 } END { print r }')"
  [ -n "$r" ] && [ "$r" -gt 0 ] || r=$(( 12 * DEMO_SCALE ))
  echo "demo: window corner radius ${r}px"
  mkdir -p "$DEMO_OUT/raw" && echo "$r" >"$DEMO_OUT/raw/corner-radius"
  magick -size "${WIN_W}x${WIN_H}" xc:black -fill white \
    -draw "roundrectangle 0,0 $(( WIN_W - 1 )),$(( WIN_H - 1 )) $r,$r" \
    -colorspace Gray "$DEMO_TMP/mask.png"
  magick -size "${cw}x${ch}" xc:black "$DEMO_TMP/mask.png" -geometry "+${m}+${m}" -composite \
    -colorspace Gray -depth 8 "$DEMO_TMP/alpha.png"
  # Soft shadow: the mask blurred (sigma 10 px logical), 3 px lower, at 33 % opacity.
  magick "$DEMO_TMP/alpha.png" -blur "0x$(( 10 * DEMO_SCALE ))" -roll "+0+$(( 3 * DEMO_SCALE ))" \
    -evaluate Multiply 0.33 "$DEMO_TMP/shadow-a.png"
  magick -size "${cw}x${ch}" xc:black "$DEMO_TMP/shadow-a.png" -alpha off -compose CopyOpacity \
    -composite "PNG32:$DEMO_TMP/shadow.png"
}

# shoot NAME: screenshot of the whole screen to $DEMO_TMP/NAME.png.
shoot() { import -window root "$DEMO_TMP/$1.png"; echo "demo: wrote $DEMO_TMP/$1.png"; }

# type_in PANE TEXT: focuses PANE and types TEXT then Return, at a readable pace.
type_in() {
  tx focus --pane "$1"
  xdotool type --delay 70 "$2"
  sleep 0.2
  xdotool key Return
}

# calibrate: screenshots of the pane menu on btop, its Profile submenu, and the tab menu.
calibrate() {
  open_menu $(pane_point "$BTOP_FX" "$BTOP_FY")
  echo "demo: menu at device $MENU_X,$MENU_Y (scale $DEMO_SCALE)"
  shoot menu
  menu_click "$ROW_X" "$PROFILE_ROW_Y"
  sleep 0.6
  shoot submenu
  xdotool key Escape
  sleep 0.3
  xdotool key Escape
  sleep 0.3
  open_menu $(tab_point 2)
  echo "demo: tab menu at device $MENU_X,$MENU_Y"
  shoot tabmenu
  xdotool key Escape
  sleep 0.3
  open_menu $(pane_point "$BAT_FX" "$BAT_FY")
  echo "demo: bat menu at device $MENU_X,$MENU_Y"
  shoot batmenu
  xdotool key Escape
}

# scroll_wheel N: N wheel-down notches with short pauses, so each step of the scroll reads.
scroll_wheel() {
  local i
  for i in $(seq 1 "$1"); do xdotool click 5; sleep 0.12; done
}

# drag_tab_to X Y: a real drag from the production tab: press, a few small moves to pass GTK's
# drag threshold, then a slow glide with pauses (so the drop indicator shows), release.
drag_tab_to() {
  glide $(tab_point 2) 30
  sleep 0.3
  xdotool mousedown 1
  sleep 0.2
  xdotool mousemove_relative -- 0 12; sleep 0.08
  xdotool mousemove_relative -- 0 12; sleep 0.08
  glide "$1" "$2" 60
  sleep 0.8   # hold over the zone: the indicator reads
  xdotool mouseup 1
}

# timeline: the ~32 s take; sleeps are the pacing, tuned on takes.
timeline() {
  type_in "$MAIN" 'fastfetch'
  park
  sleep 2.0
  type_in "$MAIN" 'cd /tmp'
  sleep 1.8   # the fractal's transition to the new folder
  # bat pane: scroll the README, then Close Pane from its menu.
  glide $(pane_point "$BAT_FX" "$BAT_FY") 30
  sleep 0.3
  xdotool click 1   # focus the pane first, as a user would
  sleep 0.4
  scroll_wheel 14
  sleep 0.4
  open_menu $(pane_point "$BAT_FX" "$BAT_FY")
  menu_click "$ROW_X" "$CLOSE_ROW_Y"
  park
  sleep 1.2   # main and btop reflow into the freed space
  switch_profile "$BTOP_FX" "$BTOP_FY" "$GRUVBOX_ROW_Y"
  park
  sleep 1.0
  # main tab: a double-click opens the rename popover.
  glide $(tab_point 1) 40
  sleep 0.3
  xdotool click --repeat 2 --delay 80 1
  sleep 0.6
  xdotool key ctrl+a
  xdotool type --delay 70 'Cool workspace'
  sleep 0.3
  xdotool key Return
  sleep 0.8
  # production tab: a click starts the migration; a click on the first tab returns to it.
  glide $(tab_point 2) 40
  sleep 0.3
  xdotool click 1
  migrate_go
  park
  sleep 2.0
  glide $(tab_point 1) 40
  sleep 0.3
  xdotool click 1
  park
  sleep 2.5   # the migration ends (~1 s after the click back): toast and indicator, a short hold
  # finale: drop the production tab on main's right edge, making it a pane next to main.
  drag_tab_to $(pane_point "$DROP_FX" "$DROP_FY")
  sleep 2.8
}
