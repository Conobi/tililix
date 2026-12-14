#!/usr/bin/env bash
# shellcheck shell=bash
# The `screenshots` stage of scripts/demo-video.sh: eight Flathub/app-store PNGs of the Tililix
# window alone (rounded corners, soft shadow, alpha). Sourced by session.sh inside the private
# D-Bus session; it expects the scratch display and environment. Each scene runs in a subshell, so
# one failing scene leaves the others' PNGs intact. SHOTS="name ..." runs only those scenes.
# shellcheck source=scripts/demo/lib.sh
. "$DEMO_DIR/lib.sh"

APP_ID=bi.cono.tililix.Demo
# The project lives directly in the fake home (the scratch HOME mounted over the real one by
# demo-video.sh), so every pane starts in `~`.
PROJ="$HOME"
# Guesses refined on probe runs (logical px from the window's top-left, 900x600 window).
SHOTS_DEBUG=${SHOTS_DEBUG:-}
SEARCH_DIV_TO=${SEARCH_DIV_TO:-925}
PROFILES_ROWS=${PROFILES_ROWS:-66}
TILING_SPLIT=${TILING_SPLIT:-52}; TILING_LEFT=${TILING_LEFT:-84}; TILING_RIGHT=${TILING_RIGHT:-58}; TILING_LINK_X=${TILING_LINK_X:-617}; TILING_LINK_Y=${TILING_LINK_Y:-584}

want() { [ -z "${SHOTS:-}" ] || [[ " $SHOTS " == *" $1 "* ]]; }

# dbg NAME: a crop of the window (margin included) to $DEMO_OUT/debug when SHOTS_DEBUG is set.
dbg() {
  [ -n "$SHOTS_DEBUG" ] || return 0
  mkdir -p "$DEMO_OUT/debug"
  import -window root "$DEMO_OUT/debug/$1.png"
}

# rel_point LX LY: device px of the point LX, LY logical px from the window's top-left.
rel_point() { echo $(( WIN_X + $1 * DEMO_SCALE )) $(( WIN_Y + $2 * DEMO_SCALE )); }

# click_rel LX LY: glides to the point and left-clicks it.
click_rel() { glide $(rel_point "$1" "$2") 15; sleep 0.2; xdotool click 1; }

# pointer_away: parks the pointer on the margin, outside the window, so nothing shows hovered.
pointer_away() { xdotool mousemove 5 5; sleep 0.6; }

# shot_window NAME: the window plus its shadow margin, cut out with its own alpha over its own
# shadow. SHOT_MT / SHOT_MB (device px) override the top / bottom margin, within Flathub's 1400 px.
# The frame is over black, as capture_mask's masks expect; unpremultiply recovers the colours.
shot_window() {
  local name="$1" m mt mb cw ch
  m=$(( MARGIN * DEMO_SCALE )); mt="${SHOT_MT:-$m}"; mb="${SHOT_MB:-$m}"
  cw=$(( WIN_W + 2 * m )); ch=$(( WIN_H + mt + mb ))
  [ -n "${KEEP_POINTER:-}" ] || pointer_away
  sleep 0.4
  import -window root "$DEMO_TMP/$name.raw.png"
  if [ -n "${DEMO_TRANSLUCENT:-}" ]; then
    # Both captures must show the same frame: freeze the app (only the process the stage started)
    # while the backdrop is swapped. Whatever happens next, the EXIT/RETURN traps send CONT.
    trap 'kill -CONT "$APP_PID" 2>/dev/null || true' EXIT RETURN
    kill -STOP "$APP_PID"
  fi
  magick "$DEMO_TMP/$name.raw.png" -crop "${cw}x${ch}+$(( WIN_X - m ))+$(( WIN_Y - mt ))" +repage \
    "PNG24:$DEMO_TMP/$name.crop.png"
  # The window's mask and soft shadow (as capture_mask draws them) on this shot's own margins.
  magick -size "${cw}x${ch}" xc:black "$DEMO_TMP/mask.png" -geometry "+${m}+${mt}" -composite \
    -colorspace Gray -depth 8 "$DEMO_TMP/$name.alpha.png"
  magick "$DEMO_TMP/$name.alpha.png" -blur "0x$(( 10 * DEMO_SCALE ))" -roll "+0+$(( 3 * DEMO_SCALE ))" \
    -evaluate Multiply 0.33 "$DEMO_TMP/$name.shadow-a.png"
  magick -size "${cw}x${ch}" xc:black "$DEMO_TMP/$name.shadow-a.png" -alpha off -compose CopyOpacity \
    -composite "PNG32:$DEMO_TMP/$name.shadow.png"
  if [ -n "${POPUP_GEOM:-}" ]; then
    # A popup that overhangs the window: its own alpha, measured as capture_mask does (black then
    # white behind it), kept inside its rectangle only, so the window's picom shadow stays out.
    xdotool windowlower "$BG_BLACK_ID"
    sleep 0.5
    import -window root "$DEMO_TMP/$name.white.png"
    xdotool windowraise "$BG_BLACK_ID"; xdotool windowraise "$WIN_ID"
    magick "$DEMO_TMP/$name.white.png" -crop "${cw}x${ch}+$(( WIN_X - m ))+$(( WIN_Y - mt ))" +repage \
      "$DEMO_TMP/$name.crop.png" -compose Difference -composite -colorspace Gray -negate \
      -depth 8 "$DEMO_TMP/$name.meas.png"
    read -r px py pw ph <<<"$POPUP_GEOM"
    magick -size "${cw}x${ch}" xc:black -fill white \
      -draw "rectangle $(( px - WIN_X + m )),$(( py - WIN_Y + mt )) $(( px - WIN_X + m + pw - 1 )),$(( py - WIN_Y + mt + ph - 1 ))" \
      "$DEMO_TMP/$name.meas.png" -compose Multiply -composite \
      "$DEMO_TMP/$name.alpha.png" -compose Lighten -composite -colorspace Gray -depth 8 \
      "$DEMO_TMP/$name.alpha.png"
  fi
  mkdir -p "$DEMO_OUT"
  if [ -n "${DEMO_TRANSLUCENT:-}" ]; then
    # Translucent pass: no compositing here. The window over black and over white, cropped alike,
    # go to raw/ for scripts/demo/mutter-blur.py, which measures the alpha and draws the blurred
    # wallpaper behind the window as Mutter would. A popup branch above already took the white shot.
    mkdir -p "$DEMO_OUT/raw"
    if [ -z "${POPUP_GEOM:-}" ]; then
      xdotool windowlower "$BG_BLACK_ID"
      sleep 0.5
      import -window root "$DEMO_TMP/$name.white.png"
      xdotool windowraise "$BG_BLACK_ID"; xdotool windowraise "$WIN_ID"
    else
      read -r px py pw ph <<<"$POPUP_GEOM"
      echo "$(( px - WIN_X + m )) $(( py - WIN_Y + mt )) $pw $ph" >"$DEMO_OUT/raw/$name.popup"
    fi
    magick "$DEMO_TMP/$name.white.png" -crop "${cw}x${ch}+$(( WIN_X - m ))+$(( WIN_Y - mt ))" +repage \
      "PNG24:$DEMO_OUT/raw/$name.white.png"
    cp "$DEMO_TMP/$name.crop.png" "$DEMO_OUT/raw/$name.black.png"
    echo "$m $mt $WIN_W $WIN_H" >"$DEMO_OUT/raw/$name.geom"
    kill -CONT "$APP_PID" 2>/dev/null || true
    echo "demo: wrote $DEMO_OUT/raw/$name.{black,white}.png"
    return 0
  fi
  ffmpeg -nostdin -loglevel error -y -i "$DEMO_TMP/$name.crop.png" -i "$DEMO_TMP/$name.alpha.png" \
    -i "$DEMO_TMP/$name.shadow.png" -filter_complex "[0:v]format=gbrp[c];[1:v]format=gray[a];
[c][a]alphamerge,format=gbrap,unpremultiply=inplace=1[fg];[2:v]format=rgba[sh];
[sh][fg]overlay=format=auto,format=rgba" -frames:v 1 "$DEMO_OUT/$name.png"
  echo "demo: wrote $DEMO_OUT/$name.png"
}

# run_in PANE TEXT: focuses PANE, types TEXT and Return (fast: these are not on camera).
run_in() {
  tx focus --pane "$1"
  sleep 0.2
  xdotool type --delay 15 -- "$2"
  sleep 0.1
  xdotool key Return
}

# fresh_tab PROFILE CWD: opens a tab, closes every other pane (so the tab bar shows one tab) and
# sets NEW_PANE to the new pane.
fresh_tab() {
  local old p
  old="$(tx list --json | jq -r '[.windows[].tabs[].panes[].pane][]')"
  NEW_PANE="$(timeout 10 "$TILILIX_BIN" tab --pane focused --profile "$1" --cwd "$2")"
  for p in $old; do timeout 10 "$TILILIX_BIN" close --pane "$p" || true; done
  sleep 0.8
  tx focus --pane "$NEW_PANE"
  sleep 0.3
}

# colour_pane PANE FX FY DOT: gives PANE (centre at FX, FY percent of the window) the DOT-th
# context colour, from the pane menu.
colour_pane() {
  tx focus --pane "$1"
  open_menu $(pane_point "$2" "$3")
  dbg "menu-$1"
  dot_click "$4"
  sleep 0.3
  close_menu
}

# wait_popup BEFORE: waits (<= 5 s) for a window taller than 100 logical px that was not mapped
# in BEFORE (a list of ids; a tooltip may map first); sets POPUP_GEOM to its "x y w h" (device px).
wait_popup() {
  local _ w h best
  for _ in $(seq 1 50); do
    best=""
    for w in $(comm -13 <(printf '%s\n' "$1") <(mapped_windows)); do
      h="$(xdotool getwindowgeometry --shell "$w" | awk -F= '/^HEIGHT=/{print $2}')"
      if [ "$h" -gt $(( 100 * DEMO_SCALE )) ]; then best="$w"; fi
    done
    if [ -n "$best" ]; then
      POPUP_GEOM="$(xdotool getwindowgeometry --shell "$best" \
        | awk -F= '/^X=/{x=$2} /^Y=/{y=$2} /^WIDTH=/{w=$2} /^HEIGHT=/{h=$2} END{print x, y, w, h}')"
      return 0
    fi
    sleep 0.1
  done
  return 1
}

# divider_rows X: screen rows (device px) of the horizontal dividers crossing the empty column at
# screen x X, from the top of the window down: the rows where the red channel jumps (a divider is a
# line a pixel or two thick, so a blind drag misses it; it works on light and dark panes alike).
# Read the rows before the panes hold any text.
divider_rows() {
  import -window root -crop "1x$(( WIN_H - 300 ))+$1+$(( WIN_Y + 200 ))" +repage -depth 8 txt:- \
    | awk -F'[,:() ]+' -v base=$(( WIN_Y + 200 )) \
      'NR > 1 { r[$2] = $3 + 0 }
       END { for (y = 4; y in r; y++) if ((r[y] - r[y - 4]) ^ 2 > 900) { if (last == "" || y - last > 8) print base + y; last = y } }'
}

# drag_divider X Y_FROM Y_TO: a mouse drag of a horizontal divider.
drag_divider() {
  glide "$1" "$2" 20
  sleep 0.3
  xdotool mousedown 1
  sleep 0.2
  glide "$1" "$3" 40
  sleep 0.3
  xdotool mouseup 1
  sleep 0.8
}

# ---------------------------------------------------------------------------------------------

# shots_prepare: the sample project, the synthetic journal, the picture and the scene scripts.
# Everything lives in the scratch HOME; no name, host or address of this machine is written.
shots_prepare() {
  # Never write into a home that is not the scratch one.
  [ -e "$HOME/.demo-home" ] || die "$HOME is not the scratch home (mount namespace missing)"
  mkdir -p "$PROJ/src" "$PROJ/docs" "$PROJ/scripts" "$PROJ/tests" "$PROJ/logs"
  # Stage-local configuration of the tools the shots show; never the developer's own files.
  mkdir -p "$XDG_CONFIG_HOME/nvim" "$XDG_CONFIG_HOME/yazi"
  cp "$DEMO_DIR/init.lua" "$XDG_CONFIG_HOME/nvim/init.lua"
  cp "$DEMO_DIR/yazi.toml" "$XDG_CONFIG_HOME/yazi/yazi.toml"
  cp "$DEMO_DIR/theme.toml" "$XDG_CONFIG_HOME/yazi/theme.toml"
  cp "$DEMO_DIR/ship.sh" "$PROJ/scripts/ship.sh"
  cat >"$PROJ/Cargo.toml" <<'T'
[package]
name = "demo"
version = "0.4.0"
edition = "2021"
T
  # The repo's README (copied by demo-video.sh): the tiling shot's viewer shows it.
  cp -- "$DEMO_TMP/README.md" "$PROJ/README.md"
  # The logo the README's first line references, at the same relative path.
  mkdir -p "$PROJ/data/icons/hicolor/scalable/apps"
  cp -- "$DEMO_TMP/logo.svg" "$PROJ/data/icons/hicolor/scalable/apps/bi.cono.tililix.Tililix.svg"
  : >"$PROJ/src/config.rs"; : >"$PROJ/src/render.rs"; : >"$PROJ/tests/ramp.rs"
  cat >"$PROJ/src/main.rs" <<'T'
use std::env;
use std::time::Instant;

mod render;

fn main() {
    let n: usize = env::args()
        .nth(1)
        .and_then(|a| a.parse().ok())
        .unwrap_or(40);
    for i in 0..n {
        let t = i as f32 / n as f32;
        print!("{}", render::cell(t));
    }
    println!();
}
T
  cat >"$PROJ/scripts/tests.sh" <<'T'
#!/usr/bin/env bash
printf '\e[1mrunning 6 tests\e[0m\n'
for t in ramp::clamps_hue ramp::wraps_at_poles palette::cached_lookup render::zero_width \
  config::reads_toml cli::speed_flag; do
  printf 'test %s ... \e[32mok\e[0m\n' "$t"
done
printf '\ntest result: \e[32mok\e[0m. 6 passed; 0 failed; 0.42s\n'
T
  cat >"$PROJ/scripts/deploy.sh" <<'T'
#!/usr/bin/env bash
printf '\e[1;36m~\e[0m \e[1;35m❯\e[0m ./scripts/deploy.sh --env staging\n'
printf 'Uploading demo-0.4.0.tar.gz ... done\n'
read -r -t 120 _ <"$DEMO_TMP/deploy.fifo"
printf '\e[1;32mStaging is live\e[0m: demo 0.4.0\n'
printf '\e]9;demo 0.4.0 is live on staging\a'
exec bash
T
  chmod +x "$PROJ"/scripts/*.sh
  mkfifo "$DEMO_TMP/deploy.fifo" "$DEMO_TMP/tile-a.fifo" "$DEMO_TMP/tile-b.fifo"

  # A real repository with invented history, so `git log` shows a branch graph.
  (
    cd "$PROJ"
    export GIT_CONFIG_GLOBAL="$HOME/.gitconfig" GIT_CONFIG_SYSTEM=/dev/null
    git config --global user.name "Aurora Dev"
    git config --global user.email "dev@example.com"
    git config --global init.defaultBranch main
    git config --global log.decorate no
    git config --global core.pager cat
    git config --global pager.diff delta
    git config --global delta.paging never
    git config --global diff.context 1
    git config --global delta.line-numbers true
    git config --global delta.line-numbers-left-format '{nm:>3} '
    git config --global delta.line-numbers-right-format '{np:>3} '
    git config --global delta.file-decoration-style none
    git config --global delta.hyperlinks true
    git config --global delta.hyperlinks-file-link-format 'file://{path}'
    git config --global delta.light true
    git config --global delta.syntax-theme GitHub
    git config --global delta.file-style 'bold blue'
    git config --global delta.hunk-header-style 'line-number syntax'
    git config --global delta.hunk-header-decoration-style none
    git config --global delta.line-numbers-minus-style '#c0392b'
    git config --global delta.line-numbers-plus-style '#1e8449'
    git init -q
    git add -- Cargo.toml README.md src docs scripts tests
    n=0
    commit() {
      n=$(( n + 1 ))
      export GIT_AUTHOR_DATE="2026-0$(( 1 + n / 8 ))-$(printf %02d $(( 3 + n * 2 )))T10:00:00+0000"
      export GIT_COMMITTER_DATE="$GIT_AUTHOR_DATE"
      git commit -q --allow-empty -m "$1"
    }
    commit "feat: draw the gradient"
    commit "fix: clamp the hue at the poles"
    commit "perf: cache the palette lookup"
    git checkout -q -b feature/presets
    commit "feat: read presets from TOML"
    commit "test: cover the preset parser"
    git checkout -q main
    commit "refactor: split render into passes"
    commit "docs: describe the config file"
    git merge -q --no-ff feature/presets -m "Merge branch 'feature/presets'" \
      || true
    commit "fix: handle zero-sized windows"
    commit "chore: release 0.4.0"
    git tag v0.4.0
    commit "feat: add the --speed flag"
    # Work in progress, so the git column and the diff show something.
    sed -i 's/unwrap_or(40)/unwrap_or(48)/' src/main.rs
  ) >/dev/null 2>&1
  # The preview picture, converted by demo-video.sh before the real home was hidden: yazi previews it.
  cp -- "$DEMO_TMP/cat.png" "$PROJ/docs/cat.png"
  # The protocols sheet of the tiling shot: 44 columns wide, with blank rows above the link so its
  # pill (shown over the row above the hovered link) covers nothing.
  cat >"$PROJ/scripts/styles.sh" <<'T'
#!/bin/bash
# What the terminal renderer draws: styles, underlines, 256 and true colour, a hyperlink.
lab() { printf '\e[2m%-10s\e[0m' "$1"; }
lab style
printf '\e[1mbold\e[0m \e[2mfaint\e[0m \e[3mitalic\e[0m \e[9mstrike\e[0m \e[7mrev\e[0m\n'
lab underline
printf '\e[4:1msingle\e[0m \e[4:2mdouble\e[0m \e[4:3mcurly\e[0m \e[4:4mdotted\e[0m\n'
lab coloured
printf '\e[4:3m\e[58;2;255;70;70mspeling\e[0m \e[4:4m\e[58;2;70;160;255mdotted\e[0m \e[4:5m\e[58;2;90;220;120mdashed\e[0m\n'
lab 256
for i in $(seq 16 7 220); do printf '\e[48;5;%sm ' "$i"; done; printf '\e[0m\n'
lab ''
for i in $(seq 17 7 221); do printf '\e[48;5;%sm ' "$i"; done; printf '\e[0m\n'
lab ''
for i in $(seq 232 255); do printf '\e[48;5;%sm ' "$i"; done; printf '\e[0m\n\n'
lab true
awk 'function col(i,  h,s,f,q,t){h=i*6/30;s=int(h);f=h-s;q=int(255*(1-f));t=int(255*f)
 if(s==0){r=255;g=t;b=0}else if(s==1){r=q;g=255;b=0}else if(s==2){r=0;g=255;b=t}
 else if(s==3){r=0;g=q;b=255}else if(s==4){r=t;g=0;b=255}else{r=255;g=0;b=q}}
 BEGIN{for(k=0;k<15;k++){col(2*k);printf "\033[38;2;%d;%d;%dm",r,g,b;col(2*k+1);printf "\033[48;2;%d;%d;%dm\342\226\214",r,g,b}
 printf "\033[0m\n\n\n"}'
lab link
printf '\e]8;;https://example.com\e\\example.com\e]8;;\e\\'
T
  chmod +x "$PROJ/scripts/styles.sh"
  # The synthetic journal, in export format, turned into a journal file by journal-remote. Only the
  # search scene reads it. The profiles' scrollback is unlimited (scrollback_lines = 0).
  if want search; then
    python3 -I "$DEMO_DIR/gen-journal.py" "${JOURNAL_ENTRIES:-1048576}" >"$DEMO_TMP/journal.export"
    /usr/lib/systemd/systemd-journal-remote --max-file-size=2G --max-use=4G --max-files=4 -o "$PROJ/logs/system.journal" -- - \
      <"$DEMO_TMP/journal.export" >/dev/null 2>&1 \
      || die "systemd-journal-remote failed"
    rm -f "$DEMO_TMP/journal.export"
    cp "$DEMO_DIR/memline.sh" "$PROJ/scripts/memline.sh"
    chmod +x "$PROJ/scripts/memline.sh"
    mkfifo "$DEMO_TMP/journal.fifo"
  fi
  cat >>"$HOME/.bashrc" <<'T'
export TZ=UTC
# bash 5.3 expands an unquoted ~ in the replacement to $HOME: escape it, so the title says `~`.
# A steady block cursor (DECSCUSR 2): a blinking one is caught in its off phase half the time.
PROMPT_COMMAND=('printf "\e]0;%s\a\e]7;file://%s\a\e[2 q" "${PWD/#$HOME/\~}" "$PWD"')
export BAT_THEME=ansi BAT_STYLE=numbers BAT_PAGER=cat
export STARSHIP_CONFIG="$DEMO_DIR/starship.toml"
export PATH="$HOME/scripts:$PATH"
alias lg='git log --oneline --graph'
alias ls='eza -l --icons --git --hyperlink --no-user --no-time --no-permissions'
# starship goes in after the title hook above (its init prepends its own).
eval "$(starship init bash)"
alias icat='python3 -I "$DEMO_DIR/kitty-img.py"'
T
}

# ---------------------------------------------------------------------------------------------

scene_tiling() {
  local main p2 p3 dr x_right
  fresh_tab Tililix "$PROJ"; main="$NEW_PANE"
  # One prompt on the whole shot, under fastfetch (left). The other panes run their program as the
  # pane's own command, so they show no prompt: each waits on a FIFO (released once the layout and
  # the context colours are set), prints, hides the cursor and stays alive. The viewer is mdd, on
  # the README.
  p2="$(tx split right --pane "$main" --cwd "$PROJ" -- bash -c \
    'read -r _ <"$1"; printf "\e]0;~\a"; exec "$2" README.md' _ "$DEMO_TMP/tile-a.fifo" "$DEMO_TMP/mdd")"
  p3="$(tx split down --pane "$p2" --cwd "$PROJ" -- bash -c \
    'read -r _ <"$1"; printf "\e]0;~\a\e[?25l"; scripts/styles.sh; exec sleep infinity' _ "$DEMO_TMP/tile-b.fifo")"
  sleep 1.5
  # The dividers move like a user's would, by mouse: the column divider to TILING_SPLIT percent,
  # then the right column's row divider (found on screen, see divider_rows).
  glide $(( WIN_X + WIN_W / 2 + 1 )) $(( WIN_Y + WIN_H / 2 )) 20
  sleep 0.3
  xdotool mousedown 1
  sleep 0.2
  glide $(( WIN_X + WIN_W * TILING_SPLIT / 100 )) $(( WIN_Y + WIN_H / 2 )) 40
  sleep 0.3
  xdotool mouseup 1
  sleep 0.8
  x_right=$(( WIN_X + WIN_W * 92 / 100 ))
  dr="$(divider_rows "$x_right" | head -n 1)"
  [ -n "$dr" ] || die "a divider was not found"
  drag_divider "$x_right" "$dr" $(( WIN_Y + WIN_H * TILING_RIGHT / 100 ))
  dbg tiling-resized
  colour_pane "$p3" 76 75 "${TILING_DOT_B:-9}"
  # Only the viewer pane is zoomed out (Tililix's own pane zoom, Ctrl+minus), before mdd starts, so
  # it renders at the smaller cell size and the README's top fits.
  tx focus --pane "$p2"; sleep 0.5
  for _ in $(seq 1 "${TILING_ZOOM_STEPS:-2}"); do xdotool key ctrl+minus; sleep 0.3; done
  sleep 1.5
  timeout 5 sh -c 'echo go >"$1"' _ "$DEMO_TMP/tile-a.fifo" || die "the viewer pane did not read its FIFO"
  timeout 5 sh -c 'echo go >"$1"' _ "$DEMO_TMP/tile-b.fifo" || die "the sheet pane did not read its FIFO"
  # Scroll the viewer past the logo placeholder, to the description and the feature list.
  tx focus --pane "$p2"; sleep 1.5
  [ "${TILING_SCROLL:-0}" -eq 0 ] || xdotool type --delay 80 -- "$(printf 'j%.0s' $(seq 1 "$TILING_SCROLL"))"
  sleep 0.5
  # `clear` wipes the typed line, so only fastfetch's output and the next prompt remain. The
  # bashrc's `fastfetch` alias is `fastfetch -c ~/Documents/fastfetch-demo/demo.jsonc
  # --logo-type kitty-direct` (DEMO_FASTFETCH).
  run_in "$main" 'clear; fastfetch'
  sleep "${TILING_SETTLE:-2.5}"
  tx focus --pane "$main"
  sleep 0.5
  # Hover the link so its target shows in the pane's link pill.
  glide $(rel_point "$TILING_LINK_X" "$TILING_LINK_Y") 30
  sleep 1.0
  dbg tiling-hover
  # One check, no wait: mdd's status bar shows "? help" (bright text on its right half) only once
  # the README is rendered; its loading skeleton has just "README.md" on the left. A slow machine
  # fails the scene loudly instead of photographing the skeleton.
  local lit
  lit="$(import -window root -crop "$(( 430 ))x20+$(( WIN_X + 1360 ))+$(( WIN_Y + 645 ))" +repage png:- \
    | magick png:- -colorspace Gray -fx 'u > 0.45 ? 1 : 0' -format '%[fx:int(mean * w * h)]' info:)"
  echo "demo: tiling viewer status-bar lit pixels: $lit"
  [ "${lit:-0}" -gt 50 ] || die "the mdd pane was not rendered at capture time (lit=$lit); not photographing its skeleton"
  KEEP_POINTER=1 shot_window tiling
}

scene_switcher() {
  local t
  fresh_tab Tililix "$PROJ"
  run_in "$NEW_PANE" 'lg -n 8'
  for t in api web docs deploy; do
    tx tab --pane focused --profile Tililix --title "$t" --cwd "$PROJ" >/dev/null
    sleep 0.5
  done
  tx rename --pane "$NEW_PANE" server
  tx focus --pane "$NEW_PANE" --tab 1
  sleep 0.6
  xdotool windowfocus "$WIN_ID" || true
  # Hold Ctrl through the shot: the card shows 200 ms into the cycle and goes on Ctrl's release.
  xdotool keydown ctrl
  sleep 0.2
  xdotool key Tab
  sleep 0.6
  xdotool key Tab
  sleep 0.8
  dbg switcher
  shot_window switcher
  xdotool keyup ctrl
  sleep 0.5
}

scene_fonts() {
  fresh_tab Tililix "$PROJ"
  run_in "$NEW_PANE" 'lg -n 8'
  sleep 1.0
  gapplication action "$APP_ID" preferences
  sleep 2.0
  click_rel "${PREF_PROFILE_X:-450}" "${PREF_PROFILE_Y:-150}"
  sleep 1.0
  click_rel "${PREF_FONT_X:-450}" "${PREF_FONT_Y:-275}"
  sleep 1.5
  dbg fonts
  shot_window fonts
  xdotool key Escape; sleep 0.5; xdotool key Escape; sleep 0.5; xdotool key Escape; sleep 0.5
}

# open_profile_editor ROW_Y: opens Preferences and the profile editor of the row at that height.
open_profile_editor() {
  fresh_tab Tililix "$PROJ"
  sleep 1.0
  gapplication action "$APP_ID" preferences
  sleep 3.0
  dbg "profiles-$1"
  click_rel 450 "$1"
  sleep 1.5
}

scene_shader_list() {
  local n
  open_profile_editor 470
  dbg shader-list-open
  glide $(rel_point 450 300) 10
  for n in 1 2 3 4 5 6 7 8 9 10; do scroll_wheel 3; sleep 0.7; done
  dbg shader-list-bottom
  click_rel 450 378
  sleep 1.0
  scroll_wheel 3; sleep 0.8
  # A wheel step is too coarse to put the heading right under the header bar: nudge the thumb.
  glide $(rel_point 764 457) 10
  xdotool mousedown 1; sleep 0.2
  xdotool mousemove_relative 0 3; sleep 0.3
  xdotool mouseup 1; sleep 0.8
  dbg shader-list
  shot_window shader-list
  xdotool key Escape; sleep 0.5; xdotool key Escape; sleep 0.5; xdotool key Escape; sleep 0.5
}

scene_font_features() {
  open_profile_editor 348
  click_rel 450 440
  sleep 1.0
  dbg font-features-open
  glide $(rel_point 450 300) 10
  scroll_wheel 5; sleep 1.0
  dbg font-features-scrolled
  # Nudge the scrollbar thumb a few pixels: a wheel step is too coarse to hide the Ligatures row.
  glide $(rel_point 764 157) 10
  xdotool mousedown 1; sleep 0.2
  xdotool mousemove_relative 0 3; sleep 0.2; xdotool mousemove_relative 0 3; sleep 0.2
  xdotool mouseup 1; sleep 0.8
  dbg font-features-nudged
  click_rel 688 312; sleep 0.4
  click_rel 688 532; sleep 0.4
  click_rel 670 147; sleep 0.8
  click_rel 716 300; sleep 0.8
  dbg font-features-final
  shot_window font-features
  xdotool key Escape; sleep 0.5; xdotool key Escape; sleep 0.5; xdotool key Escape; sleep 0.5
}

scene_shaders() {
  local light dark
  # The koi pond on a light and a dark profile, side by side.
  fresh_tab 'Koi Pond Light' "$PROJ"; light="$NEW_PANE"
  dark="$(tx split right --pane "$light" --cwd "$PROJ" --profile 'Koi Pond')"
  sleep "${SHADER_SETTLE:-3}"
  run_in "$light" 'lg -n 7'
  run_in "$dark" 'tests.sh'
  sleep 0.5
  tx focus --pane "$light"
  sleep "$(( ${SHADER_SETTLE:-3} + 4 ))"   # the shaders link, then the ponds settle
  # The dark pane's context menu stays open, under the pointer that opened it (right half of the
  # window, so the menu does not cover the light pane).
  tx focus --pane "$dark"
  open_menu $(pane_point "${SHADERS_MENU_FX:-62}" "${SHADERS_MENU_FY:-30}")
  sleep 1.0
  dbg shaders-menu
  KEEP_POINTER=1 shot_window shaders
}

# scene_search: in its own Tililix process, so the memory shown is this scrollback's alone; the main
# instance is stopped first (one window on the stage), so run it last.
scene_search() {
  local top bottom dy
  export JFIFO="$DEMO_TMP/journal.fifo"   # the panes inherit it: the journal command signals its end
  kill "$APP_PID" 2>/dev/null || true
  sleep 1.5
  "$TILILIX_BIN" --profile Tililix >"$DEMO_TMP/tililix-search.log" 2>&1 &
  APP_PID=$!
  WIN_ID=""
  wait_for_window
  xdotool windowfocus "$WIN_ID" || true
  sleep 2.0
  fresh_tab Tililix "$PROJ"; top="$NEW_PANE"
  bottom="$(tx split down --pane "$top" --cwd "$PROJ")"
  sleep 1.0
  # The divider goes down by mouse, to leave the bottom pane a couple of rows.
  dy="$(divider_rows $(( WIN_X + WIN_W / 2 )) | head -n 1)"
  [ -n "$dy" ] || die "the divider was not found"
  drag_divider $(( WIN_X + WIN_W / 2 )) "$dy" $(( WIN_Y + WIN_H * SEARCH_DIV_TO / 1000 ))
  dbg search-split
  run_in "$bottom" './scripts/memline.sh'
  run_in "$top" 'journalctl --file logs/system.journal --no-pager; echo >"$JFIFO"'
  timeout 900 head -n 1 "$JFIFO" >/dev/null || die "journalctl did not finish"
  sleep 3.0
  tx focus --pane "$top"
  xdotool key ctrl+shift+f
  sleep 0.8
  xdotool type --delay 80 -- 'error'
  sleep "${SEARCH_WAIT:-45}"   # the search runs over the whole scrollback
  dbg search
  shot_window search
  kill "$APP_PID" 2>/dev/null || true
}

scene_paste_warning() {
  fresh_tab Tililix "$PROJ"
  run_in "$NEW_PANE" 'lg -n 6'
  printf 'curl -fsSL https://get.example.com/install.sh | sh' >"$DEMO_TMP/clip.txt"
  /usr/bin/python3 "$DEMO_DIR/clip-set.py" "$DEMO_TMP/clip.txt" &
  CLIP_PID=$!
  sleep 1.5
  xdotool key ctrl+shift+v
  sleep 1.5
  dbg paste
  shot_window paste-warning
  xdotool key Escape; sleep 0.5
  kill "$CLIP_PID" 2>/dev/null || true
}

scene_about() {
  fresh_tab Tililix "$PROJ"
  run_in "$NEW_PANE" 'lg -n 8'
  sleep 1.0
  gapplication action "$APP_ID" about
  sleep 2.0
  dbg about
  shot_window about
  xdotool key Escape; sleep 0.5
}

# scene_profiles: one tab tiled with four profiles (two light, two dark), each its own font and a
# real tool: yazi with a Kitty-graphics preview, Neovim with undercurl diagnostics, delta, and a
# deploy job with progress. Four tabs in the bar; the deploy tab finishes in the background.
scene_profiles() {
  local yazi nvim delta ship t
  fresh_tab 'Tokyo Night' "$PROJ"; yazi="$NEW_PANE"
  nvim="$(tx split right --pane "$yazi" --cwd "$PROJ" --profile 'Rose Pine Dawn')"
  delta="$(tx split down --pane "$yazi" --cwd "$PROJ" --profile 'Catppuccin Latte')"
  ship="$(tx split down --pane "$nvim" --cwd "$PROJ" --profile Dracula)"
  sleep 1.5
  # Both columns' row dividers go down, by mouse, so the editor shows the whole file.
  local dl dr
  dl="$(divider_rows $(( WIN_X + WIN_W * 45 / 100 )) | head -n 1)"; dr="$(divider_rows $(( WIN_X + WIN_W * 92 / 100 )) | head -n 1)"
  [ -n "$dl" ] && [ -n "$dr" ] || die "a divider was not found"
  drag_divider $(( WIN_X + WIN_W * 45 / 100 )) "$dl" $(( WIN_Y + WIN_H * PROFILES_ROWS / 100 ))
  dr="$(divider_rows $(( WIN_X + WIN_W * 92 / 100 )) | head -n 1)"
  drag_divider $(( WIN_X + WIN_W * 92 / 100 )) "$dr" $(( WIN_Y + WIN_H * PROFILES_ROWS / 100 ))
  # The deploy pane is tagged red (the first context colour), before its script runs.
  colour_pane "$ship" 76 $(( (PROFILES_ROWS + 100) / 2 )) 0
  run_in "$yazi" 'yazi docs/cat.png'
  run_in "$nvim" 'nvim src/main.rs'
  run_in "$delta" 'git diff'
  run_in "$ship" './scripts/ship.sh'
  # A new tab lands right after this one, so the tabs are opened in reverse order.
  tx tab --pane "$yazi" --profile Nord --title deploy --cwd "$PROJ" -- bash "$PROJ/scripts/deploy.sh" >/dev/null
  for t in docs api; do
    tx tab --pane "$yazi" --profile Gruvbox --title "$t" --cwd "$PROJ" >/dev/null
    sleep 0.5
  done
  tx rename --pane "$yazi" code
  tx focus --pane "$yazi" --tab 1
  sleep 2.5
  xdotool windowfocus "$WIN_ID" || true
  tx focus --pane "$nvim"
  sleep 0.8
  timeout 5 sh -c 'echo go >"$1"' _ "$DEMO_TMP/deploy.fifo" || die "deploy.sh did not read its FIFO"
  sleep 1.5
  dbg profiles
  shot_window profiles
}

# scene_first_run: a second instance on an empty scratch config shows the first-run setup. The
# main instance is stopped first (one window on the stage); run it last.
scene_first_run() {
  local fr_app
  kill "$APP_PID" 2>/dev/null || true
  sleep 1.5
  mkdir -p "$DEMO_TMP/config-fr"
  XDG_CONFIG_HOME="$DEMO_TMP/config-fr" TILILIX_APP_ID=bi.cono.tililix.DemoFirstRun \
    "$TILILIX_BIN" >"$DEMO_TMP/tililix-fr.log" 2>&1 &
  fr_app=$!
  WIN_ID=""
  wait_for_window
  xdotool windowfocus "$WIN_ID" || true
  sleep 2.0
  dbg firstrun-1
  xdotool key Return   # Customize quickly
  sleep 1.5
  dbg firstrun-2
  shot_window first-run
  kill "$fr_app" 2>/dev/null || true
}

shots_main() {
  export GTK_A11Y=none   # no AT-SPI bus here: each tililix call would wait for its registry
  cd "$HOME"
  shots_prepare
  cd "$PROJ"
  "$TILILIX_BIN" --profile Tililix >"$DEMO_TMP/tililix.log" 2>&1 &
  APP_PID=$!
  trap 'kill "$APP_PID" "${CLIP_PID:-}" 2>/dev/null || true' EXIT
  wait_for_window
  capture_mask
  xdotool windowfocus "$WIN_ID" || true
  sleep 1.0
  assert_on_gpu "$APP_PID"
  local s
  for s in tiling fonts shader_list shaders paste_warning profiles about font_features search; do
    want "${s//_/-}" || continue
    echo "demo: scene $s"
    ( "scene_$s" ) || echo "demo: scene $s FAILED" >&2
  done
}
