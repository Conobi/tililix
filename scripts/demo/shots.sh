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
PLUS_X=${PLUS_X:-27}; PLUS_Y=${PLUS_Y:-24}
SHOTS_DEBUG=${SHOTS_DEBUG:-}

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

# ---------------------------------------------------------------------------------------------

# shots_prepare: the sample project, the synthetic journal, the picture and the scene scripts.
# Everything lives in the scratch HOME; no name, host or address of this machine is written.
shots_prepare() {
  # Never write into a home that is not the scratch one.
  [ -e "$HOME/.demo-home" ] || die "$HOME is not the scratch home (mount namespace missing)"
  mkdir -p "$PROJ/src" "$PROJ/docs" "$PROJ/scripts" "$PROJ/tests" "$PROJ/logs"
  cat >"$PROJ/Cargo.toml" <<'T'
[package]
name = "demo"
version = "0.4.0"
edition = "2021"
T
  printf '# demo\n\nA tiny gradient generator for the terminal.\n' >"$PROJ/README.md"
  : >"$PROJ/src/config.rs"; : >"$PROJ/src/render.rs"; : >"$PROJ/tests/ramp.rs"
  cat >"$PROJ/src/main.rs" <<'T'
use std::env;

mod render;

fn main() {
    let width: usize = env::args()
        .nth(1)
        .and_then(|w| w.parse().ok())
        .unwrap_or(40);
    for i in 0..width {
        let t = i as f32 / width as f32;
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
  cat >"$PROJ/scripts/build.sh" <<'T'
#!/usr/bin/env bash
for c in libc cfg-if once_cell serde toml clap demo; do
  printf '\e[1;32m   Compiling\e[0m %s\n' "$c"
done
for _ in $(seq 1 24); do printf '\e]9;4;1;60\a'; sleep 5; done
T
  cat >"$PROJ/scripts/check.sh" <<'T'
#!/usr/bin/env bash
printf '\e[1;32m     Running\e[0m integration suite (128 tests)\n'
read -r -t 120 _ <"$DEMO_TMP/check.fifo"
printf '\e[1;32m          ok\e[0m 128 passed, 0 failed\n'
printf '\e]777;notify;demo;Integration tests passed\a'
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
  mkfifo "$DEMO_TMP/check.fifo" "$DEMO_TMP/deploy.fifo"

  # A real repository with invented history, so `git log` shows a branch graph.
  (
    cd "$PROJ"
    export GIT_CONFIG_GLOBAL="$HOME/.gitconfig" GIT_CONFIG_SYSTEM=/dev/null
    git config --global user.name "Aurora Dev"
    git config --global user.email "dev@example.com"
    git config --global init.defaultBranch main
    git config --global log.decorate no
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
  ) >/dev/null 2>&1
  # A transparent emoji picture, converted by demo-video.sh before the real home was hidden.
  cp -- "$DEMO_TMP/emoji.png" "$PROJ/docs/emoji.png"
  # The style sheet printed in the right pane of images.png.
  cat >"$PROJ/scripts/styles.sh" <<'T'
#!/bin/bash
# A compact sheet of what the terminal renderer draws; every line is labelled in dim text.
lab() { printf '\e[2m%-12s\e[0m' "$1"; }
lab styles
printf '\e[1mbold\e[0m \e[2mfaint\e[0m \e[3mitalic\e[0m \e[1;3mbold-it\e[0m \e[9mstrike\e[0m \e[7mrev\e[0m\n\n'
lab underline
printf '\e[4:1msingle\e[0m \e[4:2mdouble\e[0m \e[4:3mcurly\e[0m \e[4:4mdotted\e[0m \e[4:5mdashed\e[0m\n'
lab coloured
printf '\e[4:3m\e[58;2;255;70;70mspeling\e[0m \e[4:4m\e[58;2;70;160;255mdotted\e[0m \e[4:5m\e[58;2;90;220;120mdashed\e[0m \e[4:2m\e[58;2;255;170;40mdouble\e[0m\n\n'
lab 256-colour
for i in $(seq 16 3 231 | head -36); do printf '\e[48;5;%sm ' "$i"; done; printf '\e[0m\n'
lab ''
for i in $(seq 16 3 231 | tail -n +37); do printf '\e[48;5;%sm ' "$i"; done; printf '\e[0m\n'
lab ''
for i in $(seq 232 255); do printf '\e[48;5;%sm ' "$i"; done; printf '\e[0m\n\n'
lab true-colour
awk 'function col(i,  h,s,f,q,t){h=i*6/72;s=int(h);f=h-s;q=int(255*(1-f));t=int(255*f)
 if(s==0){r=255;g=t;b=0}else if(s==1){r=q;g=255;b=0}else if(s==2){r=0;g=255;b=t}
 else if(s==3){r=0;g=q;b=255}else if(s==4){r=t;g=0;b=255}else{r=255;g=0;b=q}}
 BEGIN{for(k=0;k<36;k++){col(2*k);printf "\033[38;2;%d;%d;%dm",r,g,b;col(2*k+1);printf "\033[48;2;%d;%d;%dm\342\226\214",r,g,b}
 printf "\033[0m\n\n"}'
lab hyperlink
printf '\e]8;;https://example.com\e\\example.com\e]8;;\e\\\n'
T
  chmod +x "$PROJ/scripts/styles.sh"
  # The synthetic journal, in export format, turned into a journal file by journal-remote.
  python3 -I "$DEMO_DIR/gen-journal.py" 40000 >"$DEMO_TMP/journal.export"
  /usr/lib/systemd/systemd-journal-remote -o "$PROJ/logs/system.journal" -- - \
    <"$DEMO_TMP/journal.export" >/dev/null 2>&1 \
    || die "systemd-journal-remote failed"
  rm -f "$DEMO_TMP/journal.export"
  cat >>"$HOME/.bashrc" <<'T'
export TZ=UTC
# bash 5.3 expands an unquoted ~ in the replacement to $HOME: escape it, so the title says `~`.
PROMPT_COMMAND=('printf "\e]0;%s\a\e]7;file://%s\a" "${PWD/#$HOME/\~}" "$PWD"')
export GIT_PAGER=cat BAT_THEME=ansi BAT_STYLE=numbers BAT_PAGER=cat
alias icat='python3 -I "$DEMO_DIR/kitty-img.py"'
T
}

# ---------------------------------------------------------------------------------------------

scene_tiling() {
  local main p2 p3 p4
  fresh_tab Tililix "$PROJ"; main="$NEW_PANE"
  # Two rows, split on their own: top | bottom first, then each row in two.
  p4="$(tx split down --pane "$main" --cwd "$PROJ")"
  p2="$(tx split right --pane "$main" --cwd "$PROJ")"
  p3="$(tx split right --pane "$p4" --cwd "$PROJ")"
  sleep 0.8
  run_in "$main" 'git log --oneline --graph -n 8'
  run_in "$p2" 'bat -r 5:13 src/main.rs'
  run_in "$p3" './scripts/tests.sh'
  run_in "$p4" 'tree -C -L 1 --noreport'
  sleep 1.0
  # The bottom row's divider moves like a user's would: Shift+Alt+Left on the bottom-left pane.
  # (the key is Shift+Alt+Left, but the drag below is what a mouse user does)
  glide $(( WIN_X + WIN_W / 2 + 1 )) $(( WIN_Y + WIN_H * 80 / 100 )) 20
  sleep 0.3
  xdotool mousedown 1
  sleep 0.2
  glide $(( WIN_X + WIN_W * 35 / 100 )) $(( WIN_Y + WIN_H * 80 / 100 )) 40
  sleep 0.3
  xdotool mouseup 1
  sleep 0.5
  dbg tiling-resized
  colour_pane "$p2" 75 28 "${TILING_DOT_A:-0}"
  colour_pane "$p3" 75 80 "${TILING_DOT_B:-9}"
  tx focus --pane "$main"
  sleep 0.5
  shot_window tiling
}

scene_new_tab_menu() {
  local before
  fresh_tab Tililix "$PROJ"
  run_in "$NEW_PANE" 'git log --oneline --graph -n 8'
  sleep 1.0
  before="$(mapped_windows)"
  glide $(rel_point "$PLUS_X" "$PLUS_Y") 20
  sleep 0.3
  xdotool mousedown 1
  sleep 1.5   # past gtk-long-press-time (500 ms by default)
  wait_popup "$before" || { xdotool mouseup 1; die "the profile picker did not open"; }
  sleep 0.6
  dbg newtab-open
  # The pointer stays on the button (the popover opens under it); the picker is part of the frame.
  KEEP_POINTER=1 shot_window new-tab-menu
  xdotool mouseup 1
  sleep 0.3
  xdotool key Escape
  POPUP_GEOM=
}

scene_switcher() {
  local t
  fresh_tab Tililix "$PROJ"
  run_in "$NEW_PANE" 'git log --oneline --graph -n 8'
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
  run_in "$NEW_PANE" 'git log --oneline --graph -n 8'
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

scene_images() {
  local left right
  fresh_tab Tililix "$PROJ"; left="$NEW_PANE"
  right="$(tx split right --pane "$left" --cwd "$PROJ")"
  sleep 0.8
  # The divider moves like a user's would: a drag from the middle to 45%.
  glide $(( WIN_X + WIN_W / 2 + 1 )) $(( WIN_Y + WIN_H / 2 )) 20
  sleep 0.3
  xdotool mousedown 1
  sleep 0.2
  glide $(( WIN_X + WIN_W * 45 / 100 )) $(( WIN_Y + WIN_H / 2 )) 40
  sleep 0.3
  xdotool mouseup 1
  sleep 0.8
  dbg images-split
  run_in "$right" './scripts/styles.sh'
  run_in "$left" 'ls docs'
  sleep 0.5
  run_in "$left" 'icat docs/emoji.png 40'
  sleep 2.0
  tx focus --pane "$left"
  sleep 0.5
  # Hover the link so its target shows in the pane's link pill.
  glide $(rel_point 585 318) 30
  sleep 1.0
  dbg images-hover
  KEEP_POINTER=1 shot_window images
}

scene_shaders() {
  fresh_tab 'Koi Pond' "$PROJ"
  sleep "${SHADER_SETTLE:-3}"
  run_in "$NEW_PANE" 'git log --oneline --graph -n 7'
  sleep 0.5
  run_in "$NEW_PANE" './scripts/tests.sh'
  sleep "$(( ${SHADER_SETTLE:-3} + 4 ))"   # the shader links, then the pond settles
  shot_window shaders
}

scene_search() {
  fresh_tab Tililix "$PROJ"
  run_in "$NEW_PANE" 'journalctl --file logs/system.journal --no-pager'
  sleep "${JOURNAL_WAIT:-14}"
  xdotool key ctrl+shift+f
  sleep 0.8
  xdotool type --delay 80 -- 'error'
  sleep 3.0   # the search runs over tens of thousands of lines
  dbg search
  shot_window search
}

scene_paste_warning() {
  fresh_tab Tililix "$PROJ"
  run_in "$NEW_PANE" 'git log --oneline --graph -n 6'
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

scene_notifications() {
  local left r1 r2
  fresh_tab Tililix "$PROJ"; left="$NEW_PANE"
  r1="$(tx split right --pane "$left" --cwd "$PROJ")"
  r2="$(tx split down --pane "$r1" --cwd "$PROJ")"
  sleep 0.6
  run_in "$left" 'git log --oneline --graph -n 8'
  run_in "$r1" './scripts/build.sh'
  run_in "$r2" './scripts/check.sh'
  tx tab --pane "$left" --profile Tililix --title deploy --cwd "$PROJ" -- bash "$PROJ/scripts/deploy.sh" >/dev/null
  tx rename --pane "$left" build
  tx focus --pane "$left" --tab 1
  sleep 1.0
  xdotool windowfocus "$WIN_ID" || true
  click_rel 200 400   # a click in the left pane: the window and that pane hold the focus
  sleep 0.8
  # The tab was just left: its notification comes from the background, and the visible pane r2
  # (unfocused) is highlighted.
  timeout 5 sh -c 'echo go >"$1"' _ "$DEMO_TMP/check.fifo" || die "check.sh did not read its FIFO"
  timeout 5 sh -c 'echo go >"$1"' _ "$DEMO_TMP/deploy.fifo" || die "deploy.sh did not read its FIFO"
  sleep 1.0
  dbg notifications
  shot_window notifications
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
  for s in tiling new_tab_menu fonts shader_list images shaders search paste_warning notifications font_features; do
    want "${s//_/-}" || continue
    echo "demo: scene $s"
    ( "scene_$s" ) || echo "demo: scene $s FAILED" >&2
  done
}
