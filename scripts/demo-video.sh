#!/usr/bin/env bash
# Records the README demo video of Tililix on a private display stack, never the developer's
# session: headless mutter (GPU, no output) + a rootful Xwayland with glamor, openbox + picom
# for real window corners, a scratch HOME and config, the installed fonts. The take is an alpha
# WebM of the window alone: rounded corners and a soft shadow, an opaque terminal.
#
# Usage:
#   scripts/demo-video.sh [--scale 1|2] [--stage STAGE] [out.webm]
#     record     (default) the ~25 s take, encoded to out.webm (VP9 with alpha, <= 10 MB)
#     shot       a screenshot of the finished scene
#     measure    8 s of the scene; prints the frames actually presented per second
#     calibrate  screenshots of the pane menu and its Profile submenu (for lib.sh's offsets)
#     screenshots  the Flathub/app-store PNGs (900x600 window, alpha, shadow); out is a directory
#                (default ./screenshots); SHOTS="tiling search" runs only those
#
# Environment:
#   TILILIX_BIN    binary to run (default target/release/tililix)
#   DEMO_FASTFETCH path of a fastfetch config for the `fastfetch` typed on camera. No default:
#                  without it the plain `fastfetch` runs. Also read from ~/.config/tililix-demo.env
#                  (a shell file of VAR="value" lines, outside the repo), before HOME is swapped.
#   DEMO_LOGO      (screenshots) picture for the fastfetch logo; required
#   DEMO_PREVIEW   (screenshots) picture yazi previews in the profiles shot; required
#   DEMO_PICTURE   (screenshots) picture shown by the images shot; required
#   DEMO_MDD       (screenshots) path of the mdd Markdown viewer (default: mdd on PATH)
#   DEMO_TRANSLUCENT=1, DEMO_OPACITY  (screenshots) the translucent pass, window opacity (default 0.90);
#                  scripts/demo/translucent-compose.sh then composites it over DEMO_WALLPAPER
#   SHADER_SETTLE  seconds to let shaders link before acting (default 3)
#   KEEP=1         keep the scratch directory on success too (it is always kept on failure)
#
# GPU runs spike memory: the script refuses to start below 2000 MB available and re-runs itself
# in a systemd scope capped at 2 GB with no swap, so a runaway cannot take the session down.
set -euo pipefail

# Nothing here may reach the developer's session: no Wayland socket, no X display, and SDL
# (ffplay) on X only.
unset WAYLAND_DISPLAY DISPLAY
export SDL_VIDEODRIVER=x11

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
SCALE=1
STAGE=record
while [ $# -gt 0 ]; do
  case "$1" in
    --scale) SCALE="${2:?--scale needs 1 or 2}"; shift 2 ;;
    --stage) STAGE="${2:?--stage needs a name}"; shift 2 ;;
    -h|--help) sed -n '2,23p' "$0"; exit 0 ;;
    *) break ;;
  esac
done
if [ "$STAGE" = screenshots ]; then OUT="$(realpath -m "${1:-screenshots}")"; else OUT="$(realpath -m "${1:-demo.webm}")"; fi
case "$SCALE" in 1|2) ;; *) echo "demo-video: --scale must be 1 or 2" >&2; exit 2 ;; esac
case "$STAGE" in record|shot|measure|calibrate|screenshots) ;; *) echo "demo-video: unknown stage '$STAGE'" >&2; exit 2 ;; esac
BIN="${TILILIX_BIN:-$ROOT/target/release/tililix}"

# Personal overrides live outside the repo; read before HOME is swapped. The environment wins.
env_fastfetch="${DEMO_FASTFETCH:-}"
[ ! -r "$HOME/.config/tililix-demo.env" ] || . "$HOME/.config/tililix-demo.env"
DEMO_FASTFETCH="${env_fastfetch:-${DEMO_FASTFETCH:-}}"
[ -z "$DEMO_FASTFETCH" ] || [ -r "$DEMO_FASTFETCH" ] \
  || { echo "demo-video: fastfetch config $DEMO_FASTFETCH not found" >&2; exit 2; }
# Memory guard: GPU spikes once crashed a developer's session out of memory.
avail_mb="$(free -m | awk '/^Mem:/{print $7}')"
[ "$avail_mb" -ge 2000 ] || { echo "demo-video: only $avail_mb MB available, need 2000 (close something)" >&2; exit 2; }
if [ -z "${TILILIX_DEMO_GUARDED:-}" ]; then
  export TILILIX_DEMO_GUARDED=1
  exec systemd-run --user --scope --quiet -p MemoryMax=2G -p MemorySwapMax=0 \
    --unit="tililix-demo-$$" -- "${BASH_SOURCE[0]}" --scale "$SCALE" --stage "$STAGE" "$OUT"
fi

[ -x "$BIN" ] || { echo "demo-video: no binary at $BIN — run: cargo build --release" >&2; exit 2; }
for tool in bwrap mutter Xwayland systemd-run openbox picom xdotool ffmpeg ffplay import magick fastfetch \
  dbus-run-session fc-match jq btop; do
  command -v "$tool" >/dev/null 2>&1 || { echo "demo-video: $tool not found" >&2; exit 2; }
done
# shellcheck source=scripts/lib/x11-wm.sh
. "$ROOT/scripts/lib/x11-wm.sh"

DEMO_TMP="$(mktemp -d "${TMPDIR:-/tmp}/tililix-demo.XXXXXX")"
DEMO_HOME="$DEMO_TMP/home"
REAL_HOME="$HOME"
mkdir -p "$DEMO_HOME/.local/share" "$DEMO_TMP/config/tililix" "$DEMO_TMP/cache" "$DEMO_TMP/state"
# The developer's fonts through a read-only link: the scratch HOME would hide them from fontconfig.
if [ "$STAGE" = screenshots ]; then
  # The scratch home is mounted over the real one (bwrap below); the fonts come back read-only.
  # The fonts are bind-mounted from the real home to staging dirs (below) and linked from the
  # scratch home: a mount straight under the mounted home came out empty.
  mkdir -p "$DEMO_TMP/fonts-a"
  ln -s "$DEMO_TMP/fonts-a" "$DEMO_HOME/.local/share/fonts"
  if [ -d "$HOME/.fonts" ]; then mkdir -p "$DEMO_TMP/fonts-b"; ln -s "$DEMO_TMP/fonts-b" "$DEMO_HOME/.fonts"; fi
  : >"$DEMO_HOME/.demo-home"
else
  ln -s "$HOME/.local/share/fonts" "$DEMO_HOME/.local/share/fonts"
  [ -d "$HOME/.fonts" ] && ln -s "$HOME/.fonts" "$DEMO_HOME/.fonts"
fi
for font in 'CaskaydiaCove Nerd Font' 'ComicShannsMono Nerd Font Mono' 'Hack Nerd Font' 'Fira Code' \
  'Fantasque Sans Mono' 'Inconsolata' 'MesloLGS NF' 'Cascadia Code' 'DepartureMono Nerd Font' 'JetBrains Mono'; do
  if [ "$STAGE" = screenshots ]; then got="$(fc-match -f '%{family}' "$font")"
  else got="$(HOME="$DEMO_HOME" XDG_DATA_HOME="$DEMO_HOME/.local/share" fc-match -f '%{family}' "$font")"; fi
  case ",$got," in
    *",$font,"*) ;;
    *) echo "demo-video: font '$font' is not installed (fontconfig gave '$got')" >&2; exit 2 ;;
  esac
done

CONFIG_SRC="$ROOT/scripts/demo/config.toml"
[ "$STAGE" != screenshots ] || CONFIG_SRC="$ROOT/scripts/demo/config-shots.toml"
REPO_FOR_CONFIG="$ROOT"
if [ "$STAGE" = screenshots ]; then
  # The repo lives under the real home, which the session cannot see: ship what it needs.
  REPO_FOR_CONFIG="$DEMO_TMP/repo"
  mkdir -p "$REPO_FOR_CONFIG/data" "$DEMO_TMP/demo"
  cp -r "$ROOT/data/shaders" "$REPO_FOR_CONFIG/data/shaders"
  cp "$ROOT"/scripts/demo/* "$DEMO_TMP/demo/"
  # The fastfetch demo goes into the scratch home as ~/Documents/fastfetch-demo: the
  # given config, rewritten by fastfetch-stage.py (narrower, pride-flag colours, a portrait logo that
  # keeps its aspect ratio), with the logo picture copied next to it.
  [ -n "$DEMO_FASTFETCH" ] || { echo "demo-video: the screenshots need DEMO_FASTFETCH (fastfetch config)" >&2; exit 2; }
  mkdir -p "$DEMO_HOME/Documents/fastfetch-demo"
  [ -n "${DEMO_LOGO:-}" ] || { echo "demo-video: the screenshots need DEMO_LOGO (fastfetch logo picture)" >&2; exit 2; }
  magick "$DEMO_LOGO" PNG32:"$DEMO_HOME/Documents/fastfetch-demo/logo.png"
  python3 -I "$ROOT/scripts/demo/fastfetch-stage.py" "$DEMO_FASTFETCH" \
    "$DEMO_HOME/Documents/fastfetch-demo/demo.jsonc" "$REAL_HOME/Documents/fastfetch-demo/logo.png"
fi
sed "s|@REPO@|$REPO_FOR_CONFIG|g" "$CONFIG_SRC" >"$DEMO_TMP/config/tililix/config.toml"
# DEMO_TRANSLUCENT=1 (screenshots): the translucent pass, window opacity DEMO_OPACITY (default 0.90).
[ -z "${DEMO_TRANSLUCENT:-}" ] || sed -i 's/^background_opacity = 1.0$/background_opacity = '"${DEMO_OPACITY:-0.90}"'/' "$DEMO_TMP/config/tililix/config.toml"
cp "$ROOT/scripts/demo/bashrc" "$DEMO_HOME/.bashrc"
printf '. ~/.bashrc\n' >"$DEMO_HOME/.bash_profile"

# Window 1600x1200 logical, MARGIN px of black around it for the shadow (frames are recorded over
# black; the alpha comes from capture_mask, not from keying).
WIN_LW=1600
WIN_LH=1200
MARGIN=40
# Flathub takes at most 2000x1400: 900x600 plus a 20 px margin is 940x640 logical, 1880x1280 at 2x.
if [ "$STAGE" = screenshots ]; then WIN_LW=900; WIN_LH=600; MARGIN=20; fi
SCREEN_W=$(( (WIN_LW + 2 * MARGIN) * SCALE ))
SCREEN_H=$(( (WIN_LH + 2 * MARGIN) * SCALE ))
# Screenshots: 80 logical px of spare screen below, so a popup that hangs under the window stays on screen.
[ "$STAGE" != screenshots ] || SCREEN_H=$(( SCREEN_H + 80 * SCALE ))
magick -size "${SCREEN_W}x${SCREEN_H}" xc:black "$DEMO_TMP/background.png"
magick -size "${SCREEN_W}x${SCREEN_H}" xc:white "$DEMO_TMP/white.png"
# Scratch btop config: no process box (it lists user names), no CPU model name or temperatures
# (custom_cpu_name replaces the model string), no disks, battery or uptime, and the
# loopback interface (btop prints the interface's IP address and name in the net box; session.sh
# feeds `lo` with synthetic traffic so the graph moves). The TTY theme with no own background
# draws in the terminal's 16 colours, so the Profile switch repaints it at once.
mkdir -p "$DEMO_TMP/config/btop"
cat >"$DEMO_TMP/config/btop/btop.conf" <<'BTOP'
shown_boxes = "cpu mem net"
color_theme = "TTY"
theme_background = False
net_iface = "lo"
net_auto = False
show_disks = False
show_battery = False
custom_cpu_name = "CPU"
check_temp = False
show_uptime = False
show_gpu_info = "Off"
update_ms = 500
BTOP

pick_display() {
  local n
  for n in $(seq 90 119); do
    if [ ! -e "/tmp/.X11-unix/X$n" ] && [ ! -e "/tmp/.X$n-lock" ]; then echo "$n"; return 0; fi
  done
  return 1
}
DISPLAY_NUM="$(pick_display)" || { echo "demo-video: no free display in :90-:119" >&2; exit 2; }

OK=0
WD="tililix-demo-$$"   # mutter's Wayland socket name
XWL_PID=""
MUTTER_PID=""
BG_PID=""
BG_WHITE_PID=""
cleanup() {
  [ -z "$BG_PID" ] || kill "$BG_PID" 2>/dev/null || true
  [ -z "$BG_WHITE_PID" ] || kill "$BG_WHITE_PID" 2>/dev/null || true
  x11_wm_stop
  [ -z "$XWL_PID" ] || kill "$XWL_PID" 2>/dev/null || true
  [ -z "$MUTTER_PID" ] || kill "$MUTTER_PID" 2>/dev/null || true
  pkill -f "wayland-display $WD" 2>/dev/null || true   # mutter, under its dbus-run-session
  if [ "$OK" = 1 ] && [ -z "${KEEP:-}" ] && { [ "$STAGE" = record ] || [ "$STAGE" = screenshots ]; }; then
    rm -rf "$DEMO_TMP"
  else
    echo "demo-video: scratch files kept in $DEMO_TMP"
  fi
}
trap cleanup EXIT

# Headless mutter drives the GPU; Xwayland (glamor) gives the X11 screen Tililix, openbox, picom
# and x11grab use. mutter gets its own bus so it never talks to the developer's session.
dbus-run-session -- mutter --headless --wayland --no-x11 --virtual-monitor "${SCREEN_W}x${SCREEN_H}" \
  --wayland-display "$WD" >"$DEMO_TMP/mutter.log" 2>&1 &
MUTTER_PID=$!
for _ in $(seq 1 50); do [ -S "$XDG_RUNTIME_DIR/$WD" ] && break; sleep 0.1; done
[ -S "$XDG_RUNTIME_DIR/$WD" ] || { echo "demo-video: mutter gave no Wayland socket (see $DEMO_TMP/mutter.log)" >&2; exit 2; }
WAYLAND_DISPLAY="$WD" Xwayland ":$DISPLAY_NUM" -geometry "${SCREEN_W}x${SCREEN_H}" -glamor gl -nolisten tcp \
  >"$DEMO_TMP/xwayland.log" 2>&1 &
XWL_PID=$!
for _ in $(seq 1 50); do [ -e "/tmp/.X11-unix/X$DISPLAY_NUM" ] && break; sleep 0.1; done
[ -e "/tmp/.X11-unix/X$DISPLAY_NUM" ] || { echo "demo-video: Xwayland did not start (see $DEMO_TMP/xwayland.log)" >&2; exit 2; }
export DISPLAY=":$DISPLAY_NUM"
x11_wm_start openbox picom || exit 2
# Full-screen, undecorated picture windows are the background: no wallpaper setter is needed.
# White first, black stacked over it: capture_mask lowers the black one to photograph the white.
ffplay -loglevel quiet -noborder -left 0 -top 0 -x "$SCREEN_W" -y "$SCREEN_H" -loop 0 \
  -window_title demo-bg-white "$DEMO_TMP/white.png" &
BG_WHITE_PID=$!
sleep 1
ffplay -loglevel quiet -noborder -left 0 -top 0 -x "$SCREEN_W" -y "$SCREEN_H" -loop 0 \
  -window_title demo-bg-black "$DEMO_TMP/background.png" &
BG_PID=$!
sleep 1
BG_BLACK_ID="$(xdotool search --name demo-bg-black | head -n 1)"
[ -n "$BG_BLACK_ID" ] || { echo "demo-video: background window did not appear" >&2; exit 2; }

export LC_ALL=en_US.UTF-8 LANGUAGE=en   # the README is English
export GDK_BACKEND=x11 GDK_SCALE="$SCALE"
[ "$STAGE" != screenshots ] || DEMO_FASTFETCH="$REAL_HOME/Documents/fastfetch-demo/demo.jsonc"
export DEMO_FASTFETCH DEMO_REPO="$ROOT" MARGIN BG_BLACK_ID WIN_LW WIN_LH
[ "$STAGE" = screenshots ] && DEMO_SCRIPTS="$DEMO_TMP/demo" || DEMO_SCRIPTS="$ROOT/scripts/demo"
export DEMO_OUT="$OUT" DEMO_DIR="$DEMO_SCRIPTS" DEMO_TMP DEMO_SCALE="$SCALE" DEMO_STAGE="$STAGE"
export SCREEN_W SCREEN_H TILILIX_BIN="$BIN" TILILIX_APP_ID=bi.cono.tililix.Demo
[ "$STAGE" = screenshots ] || export HOME="$DEMO_HOME"
export SHELL=/bin/bash XDG_CONFIG_HOME="$DEMO_TMP/config"
export XDG_DATA_HOME="$DEMO_HOME/.local/share" XDG_CACHE_HOME="$DEMO_TMP/cache" XDG_STATE_HOME="$DEMO_TMP/state"
if [ "$STAGE" = screenshots ]; then
  # Mount namespace: the scratch home replaces the real one, so panes show `~` and nothing of the
  # real home exists inside. DEMO_HOME is checked by shots.sh (.demo-home) before it writes.
  # The picture for images.png is converted to RGBA outside the namespace (the original is only
  # read), because the real home is hidden inside.
  [ -n "${DEMO_PICTURE:-}" ] || { echo "demo-video: the screenshots need DEMO_PICTURE (picture shown by the images shot)" >&2; exit 2; }
  magick "$DEMO_PICTURE" PNG32:"$DEMO_TMP/emoji.png"
  # mdd (a static binary, copied read-only) and the repo's README, for the tiling shot's viewer pane.
  DEMO_MDD="${DEMO_MDD:-$(command -v mdd || true)}"
  [ -n "$DEMO_MDD" ] || { echo "demo-video: the screenshots need mdd (put it on PATH or set DEMO_MDD)" >&2; exit 2; }
  install -m 0555 "$DEMO_MDD" "$DEMO_TMP/mdd"
  cp -- "$ROOT/README.md" "$DEMO_TMP/README.md"
  cp -- "$ROOT/data/icons/hicolor/scalable/apps/bi.cono.tililix.Tililix.svg" "$DEMO_TMP/logo.svg"
  # (tililix.png is no longer previewed.)
  rsvg-convert -w 480 -h 480 "$ROOT/data/icons/hicolor/scalable/apps/bi.cono.tililix.Tililix.svg" -o "$DEMO_TMP/tililix.png"
  # The picture yazi previews in the profiles shot, converted before the real home is hidden.
  [ -n "${DEMO_PREVIEW:-}" ] || { echo "demo-video: the screenshots need DEMO_PREVIEW (picture yazi previews)" >&2; exit 2; }
  magick "$DEMO_PREVIEW" PNG32:"$DEMO_TMP/cat.png"
  bwrap_args=(--dev-bind / / --ro-bind "$REAL_HOME/.local/share/fonts" "$DEMO_TMP/fonts-a")
  [ ! -d "$REAL_HOME/.fonts" ] || bwrap_args+=(--ro-bind "$REAL_HOME/.fonts" "$DEMO_TMP/fonts-b")
  bwrap_args+=(--bind "$DEMO_HOME" "$REAL_HOME")
  bwrap "${bwrap_args[@]}" -- dbus-run-session -- bash "$DEMO_DIR/session.sh"
else
  dbus-run-session -- bash "$DEMO_DIR/session.sh"
fi

case "$STAGE" in
  measure)
    kept="$(ffmpeg -nostdin -i "$DEMO_TMP/raw.mkv" -vf 'mpdecimate=hi=1:lo=1:frac=0,showinfo' \
      -fps_mode vfr -f null - 2>&1 | grep -c ' n: *[0-9]')"
    secs="$(ffprobe -v error -show_entries format=duration -of csv=p=0 "$DEMO_TMP/raw.mkv")"
    awk -v k="$kept" -v s="$secs" 'BEGIN{printf "demo-video: %d distinct frames in %.1f s = %.1f fps\n", k, s, k/s}'
    ;;
  record)
    # Frames are over black: the static alpha is attached, then unpremultiply recovers the true
    # colours (corners included, whatever the panes show), and the window goes over the shadow.
    read -r wx wy ww wh <"$DEMO_TMP/window.geom"
    m=$(( MARGIN * SCALE ))
    cw=$(( ww + 2 * m )); ch=$(( wh + 2 * m ))
    filter="[0:v]crop=$cw:$ch:$(( wx - m )):$(( wy - m )),format=gbrp[c];
[1:v]format=gray[a];
[c][a]alphamerge,format=gbrap,unpremultiply=inplace=1[fg];
[2:v]format=rgba[sh];
[sh][fg]overlay=format=auto:shortest=1,format=yuva420p"
    dur="$(ffprobe -v error -show_entries format=duration -of csv=p=0 "$DEMO_TMP/raw.mkv")"
    crf=18
    while :; do
      ffmpeg -nostdin -loglevel error -y -ss 0.5 -i "$DEMO_TMP/raw.mkv" \
        -framerate 30 -loop 1 -t "$dur" -i "$DEMO_TMP/alpha.png" \
        -framerate 30 -loop 1 -t "$dur" -i "$DEMO_TMP/shadow.png" -filter_complex "$filter" \
        -c:v libvpx-vp9 -pix_fmt yuva420p -b:v 0 -crf "$crf" -row-mt 1 -auto-alt-ref 0 -cpu-used 2 -deadline good -tune-content screen -an "$OUT"
      [ "$(stat -c %s "$OUT")" -le 10485760 ] && break
      crf=$(( crf + 3 ))
      [ "$crf" -le 50 ] || { echo "demo-video: still over 10 MB at crf 50" >&2; exit 1; }
    done
    echo "demo-video: wrote $OUT ($(du -h "$OUT" | cut -f1), crf $crf)"
    ;;
esac
OK=1
cg="/sys/fs/cgroup$(cut -d: -f3 /proc/self/cgroup)"
[ ! -r "$cg/memory.peak" ] || echo "demo-video: peak memory $(( $(cat "$cg/memory.peak") / 1048576 )) MB"
