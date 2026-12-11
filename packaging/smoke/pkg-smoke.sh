#!/usr/bin/env bash
# Package smoke test, run inside a clean container of the target distribution
# (packaging/smoke/run.sh is the host side).
#
#   pkg-smoke.sh install --package FILE --name PKG --version X.Y.Z [--lint]
#   pkg-smoke.sh verify  --name PKG --display x11|wayland|both|none
#   pkg-smoke.sh session x11|wayland [--with-wm]
#
# install runs with the network on, verify with it off (two podman runs, see
# run.sh). Both refuse to run outside a container that run.sh started.
# session is internal: it runs the display assertions on the display it finds
# and refuses unless TILILIX_SMOKE_SESSION=1, which only this script (under a
# private Xvfb or headless compositor) and the NixOS VM test export.
#
# Every wait blocks on a primitive with a deadline: a FIFO read under
# `timeout`, Xvfb's -displayfd, the compositor's child process, `tail --pid`.
# There is no polling loop anywhere.

SMOKE_USER=smoke
SMOKE_FS_ROOT="${SMOKE_FS_ROOT:-}"
SELF="$(readlink -f "${BASH_SOURCE[0]}")"
SMOKE_DIR="$(dirname "$SELF")"
CURRENT_STEP=startup
SESSION_TMP=""
APP_PID=""
WM_PID=""

# Deadlines, seconds.
T_FIRST="${SMOKE_T_FIRST:-120}"   # first window: llvmpipe, GL context, PTY, spawn
T_PANE="${SMOKE_T_PANE:-60}"
T_PROBE="${SMOKE_T_PROBE:-150}"   # includes a Neovim TUI start and a tmux start
T_START="${SMOKE_T_START:-30}"
T_EXIT="${SMOKE_T_EXIT:-30}"

# Where the unprivileged user keeps its scratch state (container modes).
SMOKE_HOME="/home/$SMOKE_USER/scratch"
SMOKE_RUNTIME="/tmp/xdg-runtime-$SMOKE_USER"
USER_ENV=()

fail() {
  printf 'FAIL [%s]: %s\n' "$CURRENT_STEP" "$*" >&2
  exit 1
}

step() {
  CURRENT_STEP="$1"
  shift
  printf '== %s\n' "$CURRENT_STEP"
  "$@"
  printf 'ok: %s\n' "$CURRENT_STEP"
}

# --- pure helpers (unit-tested by tests/pkg-smoke.bats) ------------------------------

# detect_family: debian | fedora | arch, from os-release ID / ID_LIKE.
detect_family() {
  local id like
  # shellcheck source=/dev/null
  id="$(. "${OS_RELEASE:-/etc/os-release}" && printf '%s' "${ID:-}")"
  # shellcheck source=/dev/null
  like="$(. "${OS_RELEASE:-/etc/os-release}" && printf '%s' "${ID_LIKE:-}")"
  case " $id $like " in
    *" debian "* | *" ubuntu "*) echo debian ;;
    *" fedora "* | *" rhel "*) echo fedora ;;
    *" arch "*) echo arch ;;
    *) return 1 ;;
  esac
}

# version_of_file FILE: the X.Y.Z in a package file name.
version_of_file() {
  local base
  base="$(basename "$1")"
  [[ "$base" =~ ([0-9]+\.[0-9]+\.[0-9]+) ]] || return 1
  printf '%s\n' "${BASH_REMATCH[1]}"
}

# notice_dir PKG: where the package installs its licence and notices; Arch
# names the directory after the package (tililix or tililix-bin).
notice_dir() {
  case "$(detect_family)" in
    debian) echo /usr/share/doc/tililix ;;
    fedora) echo /usr/share/licenses/tililix ;;
    arch) echo "/usr/share/licenses/$1" ;;
  esac
}

# require_container: the install and verify modes touch the system package
# manager and start display servers; they run only in a container the driver
# started, with no host display, runtime dir or GPU visible.
require_container() {
  local root="$SMOKE_FS_ROOT"
  [ "${TILILIX_SMOKE_CONTAINER:-}" = 1 ] ||
    fail "TILILIX_SMOKE_CONTAINER is not 1: run through packaging/smoke/run.sh"
  [ -e "$root/run/.containerenv" ] || [ -e "$root/.dockerenv" ] || fail "not inside a container"
  [ ! -e "$root/dev/dri" ] || fail "/dev/dri is visible: the smoke test never uses a host GPU"
  if [ -d "$root/tmp/.X11-unix" ] && [ -n "$(ls -A "$root/tmp/.X11-unix")" ]; then
    fail "a host X11 socket is visible in /tmp/.X11-unix"
  fi
  if [ -d "$root/run/user" ] && [ -n "$(ls -A "$root/run/user")" ]; then
    fail "a host runtime directory is visible in /run/user"
  fi
}

# mutter_flags HELP_TEXT: the mutter options to pass, one per line, limited to
# those the help lists (GNOME 49/50 dropped X11 pieces); fails without the
# headless virtual-monitor path.
mutter_flags() {
  local help="$1" flag
  for flag in --wayland --no-x11 --sm-disable; do
    if grep -q -- "$flag" <<<"$help"; then printf '%s\n' "$flag"; fi
  done
  grep -q -- '--headless' <<<"$help" && grep -q -- '--virtual-monitor' <<<"$help" || return 1
  printf '%s\n' --headless
}

# pick_compositor: mutter when it can run headless with a virtual monitor,
# else cage; SMOKE_COMPOSITOR=mutter|cage forces one.
pick_compositor() {
  local help=""
  case "${SMOKE_COMPOSITOR:-auto}" in
    mutter | cage)
      echo "$SMOKE_COMPOSITOR"
      return 0
      ;;
  esac
  if command -v mutter >/dev/null 2>&1; then
    help="$(mutter --help 2>&1 || true)"
    if mutter_flags "$help" >/dev/null; then
      echo mutter
      return 0
    fi
  fi
  if command -v cage >/dev/null 2>&1; then
    echo cage
    return 0
  fi
  return 1
}

# --- unprivileged user ----------------------------------------------------------------

prepare_user() {
  SMOKE_HOME="$(mktemp -d "/home/$SMOKE_USER/scratch.XXXXXX")"
  chown "$SMOKE_USER" "$SMOKE_HOME"
  chmod 700 "$SMOKE_HOME"
  install -d -o "$SMOKE_USER" -m 700 "$SMOKE_RUNTIME"
  USER_ENV=(
    "HOME=$SMOKE_HOME"
    "XDG_CONFIG_HOME=$SMOKE_HOME/.config"
    "XDG_CACHE_HOME=$SMOKE_HOME/.cache"
    "XDG_DATA_HOME=$SMOKE_HOME/.local/share"
    "XDG_RUNTIME_DIR=$SMOKE_RUNTIME"
    "PATH=/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin"
    "LC_ALL=C.UTF-8"
    "LANG=C.UTF-8"
    "LIBGL_ALWAYS_SOFTWARE=1"
    "SHELL=/bin/sh"
    "USER=$SMOKE_USER"
    "LOGNAME=$SMOKE_USER"
  )
  # An empty config.toml reads as the defaults and keeps first-run setup away.
  as_user mkdir -p "$SMOKE_HOME/.config/tililix"
  as_user touch "$SMOKE_HOME/.config/tililix/config.toml"
}

# as_user CMD...: runs CMD as the smoke user in an empty environment. chroot
# to / is the one privilege drop every base image has (coreutils); Fedora's
# minimal image ships neither runuser nor su.
as_user() {
  chroot --userspec="$SMOKE_USER" / env -i "${USER_ENV[@]}" "$@"
}

# --- package manager ------------------------------------------------------------------

install_package() {
  local file="$1" staged
  # Root-owned copy readable by apt's sandbox user; the mounted dist dir may not be.
  staged="$(mktemp -d /var/tmp/smoke-pkg.XXXXXX)"
  chmod 755 "$staged"
  cp -- "$file" "$staged/"
  chmod 644 "$staged/$(basename "$file")"
  file="$staged/$(basename "$file")"
  case "$(detect_family)" in
    debian)
      apt-get update -qq
      DEBIAN_FRONTEND=noninteractive apt-get install -y "$file"
      ;;
    fedora) dnf install -y "$file" ;;
    arch)
      pacman -Syu --noconfirm
      pacman -U --noconfirm "$file"
      ;;
  esac
}

# Test-only tools, installed after the package so its own dependencies are what
# pulled the runtime. A missing tool is caught by require_tools; fix the name here.
install_tools() {
  case "$(detect_family)" in
    debian)
      DEBIAN_FRONTEND=noninteractive apt-get install -y \
        xvfb openbox dbus mutter cage neovim tmux ncurses-bin \
        desktop-file-utils appstream mesa-utils libgl1-mesa-dri util-linux
      ;;
    fedora)
      dnf install -y \
        xorg-x11-server-Xvfb openbox dbus-daemon dbus-tools mutter cage neovim tmux ncurses \
        desktop-file-utils appstream mesa-dri-drivers egl-utils util-linux
      ;;
    arch)
      pacman -S --noconfirm --needed \
        xorg-server-xvfb openbox dbus mutter cage neovim tmux ncurses \
        desktop-file-utils appstream mesa mesa-utils util-linux
      ;;
  esac
  # An empty machine-id (systemd's "not yet initialised", as Arch Linux ARM images ship) makes
  # --ensure fail instead of writing one.
  [ -s /etc/machine-id ] || rm -f /etc/machine-id
  dbus-uuidgen --ensure=/etc/machine-id
}

install_lint_tools() {
  case "$(detect_family)" in
    debian) DEBIAN_FRONTEND=noninteractive apt-get install -y lintian ;;
    fedora) dnf install -y rpmlint ;;
    arch) pacman -S --noconfirm --needed namcap ;;
  esac
}

require_tools() {
  local tool
  for tool in Xvfb openbox dbus-run-session dbus-uuidgen nvim tmux infocmp \
    desktop-file-validate appstreamcli eglinfo chroot timeout tail; do
    command -v "$tool" >/dev/null 2>&1 || fail "test tool missing: $tool (fix install_tools)"
  done
  pick_compositor >/dev/null || fail "neither a headless-capable mutter nor cage is installed"
}

remove_package() {
  local name="$1"
  case "$(detect_family)" in
    debian) DEBIAN_FRONTEND=noninteractive apt-get remove --purge -y "$name" ;;
    fedora) dnf remove -y "$name" ;;
    arch) pacman -Rns --noconfirm "$name" ;;
  esac
}

# --- install-phase checks -------------------------------------------------------------

check_ldd() {
  local out
  out="$(ldd /usr/bin/tililix)" || fail "ldd failed on /usr/bin/tililix"
  if grep -q 'not found' <<<"$out"; then
    printf '%s\n' "$out" >&2
    fail "unresolved shared libraries (a Depends entry is missing)"
  fi
}

# libepoxy loads EGL at run time, so ldd cannot see it; the package must pull it.
check_egl_runtime() {
  ldconfig -p | grep -q 'libEGL\.so\.1' || fail "libEGL.so.1 is not installed by the package's dependencies"
}

check_cli() {
  local expected="$1" out
  out="$(as_user tililix --version)" || fail "tililix --version failed"
  [ "$out" = "tililix $expected" ] || fail "--version printed '$out', expected 'tililix $expected'"
  as_user tililix check >/dev/null || fail "tililix check failed"
}

check_files() {
  local f dir mo
  dir="$(notice_dir "$1")"
  for f in \
    /usr/bin/tililix \
    /usr/share/applications/bi.cono.tililix.Tililix.desktop \
    /usr/share/metainfo/bi.cono.tililix.Tililix.metainfo.xml \
    /usr/share/icons/hicolor/scalable/apps/bi.cono.tililix.Tililix.svg \
    /usr/share/icons/hicolor/symbolic/apps/bi.cono.tililix.Tililix-symbolic.svg \
    /usr/share/terminfo/x/xterm-tililix-256color \
    /usr/share/nautilus-python/extensions/tililix.py \
    /usr/share/locale/fr/LC_MESSAGES/tililix.mo \
    "$dir/LICENSE" \
    "$dir/THIRD-PARTY-NOTICES"; do
    [ -e "$f" ] || fail "missing file: $f"
  done
  [ -n "$(find "$dir" -iname 'LICENSES*' -print -quit)" ] || fail "no font licences under $dir"
  mo="$(find /usr/share/locale -path '*/LC_MESSAGES/tililix.mo' | wc -l)"
  [ "$mo" -ge 10 ] || fail "only $mo catalogues installed"
}

run_lint() {
  local file="$1" kind
  case "$(detect_family)" in
    debian) kind=deb ;;
    fedora) kind=rpm ;;
    arch) kind=arch ;;
  esac
  install_lint_tools
  "$SMOKE_DIR/lint.sh" "$kind" "$file" "$SMOKE_DIR/../lint-allow.txt"
}

install_main() {
  local pkgfile="" name="" version="" lint=0
  while [ $# -gt 0 ]; do
    case "$1" in
      --package) pkgfile="$2"; shift 2 ;;
      --name) name="$2"; shift 2 ;;
      --version) version="$2"; shift 2 ;;
      --lint) lint=1; shift ;;
      *) fail "install: unknown option $1" ;;
    esac
  done
  require_container
  [ -f "$pkgfile" ] && [ -n "$name" ] && [ -n "$version" ] ||
    fail "usage: install --package FILE --name PKG --version X.Y.Z [--lint]"
  unset DISPLAY WAYLAND_DISPLAY
  CURRENT_STEP=prepare
  prepare_user
  step "install the package" install_package "$pkgfile"
  step "shared libraries resolve" check_ldd
  step "EGL runtime installed" check_egl_runtime
  step "version and check" check_cli "$version"
  step "installed files" check_files "$name"
  step "install the test tools" install_tools
  step "test tools present" require_tools
  if [ "$lint" = 1 ]; then step "lint" run_lint "$pkgfile"; fi
}

# --- verify phase ---------------------------------------------------------------------

check_offline() {
  local nets
  nets="$(find "$SMOKE_FS_ROOT/sys/class/net" -mindepth 1 -maxdepth 1 ! -name lo | wc -l)"
  [ "$nets" -eq 0 ] || fail "a network interface other than lo exists: verify must run with --network=none"
}

check_validators() {
  desktop-file-validate /usr/share/applications/bi.cono.tililix.Tililix.desktop ||
    fail "desktop-file-validate"
  appstreamcli validate --no-net /usr/share/metainfo/bi.cono.tililix.Tililix.metainfo.xml ||
    fail "appstreamcli validate"
  as_user infocmp -x xterm-tililix-256color >/dev/null || fail "infocmp -x xterm-tililix-256color"
}

# Kills everything the smoke user runs (the display server, the compositor).
stop_user_processes() {
  # The shell builtin: the container may have no procps kill/pkill.
  as_user bash -c 'kill -TERM -1' 2>/dev/null || true
}

require_display_number() {
  [ -n "$1" ] || fail "Xvfb exited before reporting a display number (see $2)"
}

run_x11() {
  local d num xpid
  d="$(as_user mktemp -d "$SMOKE_RUNTIME/x11.XXXXXX")"
  as_user mkfifo "$d/display"
  # shellcheck disable=SC2016  # $1 and $2 belong to the inner shell
  as_user sh -c 'exec Xvfb -displayfd 3 -screen 0 1280x800x24 -nolisten tcp 3>"$1" >"$2" 2>&1' \
    sh "$d/display" "$d/xvfb.log" &
  xpid=$!
  num="$(as_user timeout "$T_START" head -n 1 "$d/display")" ||
    fail "Xvfb reported no display number (see $d/xvfb.log)"
  require_display_number "$num" "$d/xvfb.log"
  as_user env "DISPLAY=:$num" TILILIX_SMOKE_SESSION=1 "SMOKE_RESULT=$d/result" \
    dbus-run-session -- "$SELF" session x11 --with-wm || true
  stop_user_processes
  wait "$xpid" 2>/dev/null || true
  [ "$(cat "$d/result" 2>/dev/null)" = ok ] || fail "the X11 session did not finish ok"
}

run_wayland() {
  local d comp help
  local -a flags
  d="$(as_user mktemp -d "$SMOKE_RUNTIME/wl.XXXXXX")"
  comp="$(pick_compositor)" || fail "no headless Wayland compositor"
  printf 'compositor: %s\n' "$comp"
  case "$comp" in
    mutter)
      help="$(mutter --help 2>&1 || true)"
      mapfile -t flags < <(mutter_flags "$help")
      as_user env TILILIX_SMOKE_SESSION=1 "SMOKE_RESULT=$d/result" \
        dbus-run-session -- mutter "${flags[@]}" --virtual-monitor 1280x800 -- \
        "$SELF" session wayland || true
      ;;
    cage)
      as_user env TILILIX_SMOKE_SESSION=1 "SMOKE_RESULT=$d/result" \
        WLR_BACKENDS=headless WLR_LIBINPUT_NO_DEVICES=1 WLR_RENDERER=pixman \
        dbus-run-session -- cage -- "$SELF" session wayland || true
      ;;
  esac
  stop_user_processes
  [ "$(cat "$d/result" 2>/dev/null)" = ok ] || fail "the Wayland session ($comp) did not finish ok"
}

check_removed() {
  local left
  local r="${SMOKE_FS_ROOT:-}"
  # /var and /opt too, minus the package managers' own records, caches and logs
  # and this script's staged copy of the package.
  left="$(find "$r/usr" "$r/etc" "$r/var" "$r/opt" \
    \( -path "$r/var/lib/dpkg" -o -path "$r/var/lib/rpm" -o -path "$r/var/lib/pacman" \
       -o -path "$r/var/lib/dnf" -o -path "$r/var/cache" -o -path "$r/var/log" \
       -o -path "$r/var/tmp/smoke-pkg.*" \) -prune -o \
    -iname '*tililix*' -print 2>/dev/null | head -n 20)"
  [ -z "$left" ] || fail "files remain after removal: $left"
}

verify_main() {
  local name="" display=both
  while [ $# -gt 0 ]; do
    case "$1" in
      --name) name="$2"; shift 2 ;;
      --display) display="$2"; shift 2 ;;
      *) fail "verify: unknown option $1" ;;
    esac
  done
  require_container
  [ -n "$name" ] || fail "usage: verify --name PKG [--display x11|wayland|both|none]"
  unset DISPLAY WAYLAND_DISPLAY
  CURRENT_STEP=prepare
  prepare_user
  step "network is off" check_offline
  step "validators" check_validators
  case "$display" in x11 | both) step "X11 session" run_x11 ;; esac
  case "$display" in wayland | both) step "Wayland session" run_wayland ;; esac
  step "uninstall" remove_package "$name"
  step "no files remain" check_removed
}

# --- session: runs under a private display --------------------------------------------

dump_logs() {
  local f
  [ -n "$SESSION_TMP" ] || return 0
  for f in "$SESSION_TMP"/*.log; do
    [ -e "$f" ] || continue
    printf -- '--- %s (last 60 lines)\n' "$f" >&2
    tail -n 60 "$f" >&2 || true
  done
}

session_exit() {
  local rc=$?
  [ "$rc" -eq 0 ] || dump_logs
  [ -z "$APP_PID" ] || kill "$APP_PID" 2>/dev/null || true
  [ -z "$WM_PID" ] || kill "$WM_PID" 2>/dev/null || true
  [ -z "$SESSION_TMP" ] || rm -rf "$SESSION_TMP"
  return "$rc"
}

gl_precondition() {
  local platform="$1" out
  out="$(eglinfo -B -p "$platform" 2>&1 || true)"
  if ! grep -qE 'OpenGL core profile version: (3\.[3-9]|[4-9]\.)|OpenGL ES profile version: OpenGL ES [3-9]\.' <<<"$out"; then
    printf '%s\n' "$out" >&2
    fail "no OpenGL 3.3 / GLES 3.0 on the $platform display"
  fi
}

session_main() {
  local kind="${1:-}" with_wm=0 first second panes probe term_expect rc
  shift || true
  [ "${1:-}" != "--with-wm" ] || with_wm=1
  [ "${TILILIX_SMOKE_SESSION:-}" = 1 ] ||
    fail "refusing to use a display: TILILIX_SMOKE_SESSION is not 1"
  command -v tililix >/dev/null 2>&1 || fail "tililix is not on PATH"
  term_expect="${SMOKE_EXPECT_TERM:-xterm-tililix-256color}"

  SESSION_TMP="$(mktemp -d "${XDG_RUNTIME_DIR:-/tmp}/tililix-smoke.XXXXXX")"
  trap session_exit EXIT
  export HOME="$SESSION_TMP/home"
  export XDG_CONFIG_HOME="$HOME/.config" XDG_CACHE_HOME="$HOME/.cache" XDG_DATA_HOME="$HOME/.local/share"
  mkdir -p "$XDG_CONFIG_HOME/tililix" "$XDG_CACHE_HOME" "$XDG_DATA_HOME"
  : >"$XDG_CONFIG_HOME/tililix/config.toml"
  export LC_ALL=C.UTF-8 LIBGL_ALWAYS_SOFTWARE=1 SHELL=/bin/sh
  unset ENV TILILIX_PANE TILILIX_APP_ID COLORTERM

  CURRENT_STEP="$kind display"
  case "$kind" in
    x11)
      export GDK_BACKEND=x11
      unset WAYLAND_DISPLAY
      [ -n "${DISPLAY:-}" ] || fail "no DISPLAY"
      gl_precondition x11
      if [ "$with_wm" = 1 ]; then
        openbox >"$SESSION_TMP/openbox.log" 2>&1 &
        WM_PID=$!
      fi
      ;;
    wayland)
      export GDK_BACKEND=wayland
      unset DISPLAY
      [ -n "${WAYLAND_DISPLAY:-}" ] || fail "no WAYLAND_DISPLAY (the compositor did not export one)"
      gl_precondition wayland
      ;;
    *) fail "session: unknown display kind '$kind'" ;;
  esac

  mkfifo "$SESSION_TMP/term" "$SESSION_TMP/tab" "$SESSION_TMP/probe"

  CURRENT_STEP="first window"
  # shellcheck disable=SC2016  # $TERM and $1 must expand in the pane's shell
  tililix --no-shaders -e sh -c 'printf "%s\n" "$TERM" >"$1"; exec sleep 600' sh "$SESSION_TMP/term" \
    >"$SESSION_TMP/tililix.log" 2>&1 </dev/null &
  APP_PID=$!
  if ! first="$(timeout "$T_FIRST" head -n 1 "$SESSION_TMP/term")"; then
    if kill -0 "$APP_PID" 2>/dev/null; then
      fail "no pane within ${T_FIRST}s although tililix is running"
    fi
    rc=0
    wait "$APP_PID" || rc=$?
    APP_PID=""
    fail "tililix exited ($rc) before a pane opened (OpenGL alert? see tililix.log)"
  fi
  [ "$first" = "$term_expect" ] || fail "the first pane saw TERM=$first, expected $term_expect"

  CURRENT_STEP="list panes"
  panes="$(tililix list panes --json)" || fail "tililix list panes --json failed"
  grep -q '"pane"' <<<"$panes" || fail "list panes --json shows no pane: $panes"

  CURRENT_STEP="tab -e"
  # shellcheck disable=SC2016  # $TERM and $1 must expand in the pane's shell
  tililix tab --pane focused -e sh -c 'printf "%s\n" "$TERM" >"$1"' sh "$SESSION_TMP/tab" \
    >"$SESSION_TMP/tab.log" 2>&1 || fail "tililix tab -e failed"
  second="$(timeout "$T_PANE" head -n 1 "$SESSION_TMP/tab")" || fail "the tab -e command never ran"
  [ "$second" = "$term_expect" ] || fail "the tab saw TERM=$second, expected $term_expect"

  CURRENT_STEP="terminal capabilities"
  tililix tab --pane focused -e "$SMOKE_DIR/probe-pane.sh" "$SESSION_TMP/probe" \
    >"$SESSION_TMP/probe-tab.log" 2>&1 || fail "could not start the probe pane"
  probe="$(timeout "$T_PROBE" cat "$SESSION_TMP/probe")" || fail "the probe pane reported nothing"
  printf '%s\n' "$probe"
  for want in "term=$term_expect" infocmp=ok smulx=1 setulc=1 sync=1 truecolor=1 nvim_rgb=true \
    "tmux_term=$term_expect" tmux_rgb=1 tmux_smulx=1 tmux_setulc=1 tmux_sync=1; do
    grep -Fxq -- "$want" <<<"$probe" || fail "probe: expected '$want'"
  done
  CURRENT_STEP="close"
  tililix close window --pane focused >"$SESSION_TMP/close.log" 2>&1 || fail "tililix close window failed"
  timeout "$T_EXIT" tail --pid="$APP_PID" -f /dev/null ||
    fail "tililix still running ${T_EXIT}s after close"
  rc=0
  wait "$APP_PID" || rc=$?
  APP_PID=""
  [ "$rc" -eq 0 ] || fail "tililix exited with $rc after close"

  if [ -n "${SMOKE_RESULT:-}" ]; then printf 'ok\n' >"$SMOKE_RESULT"; fi
  printf 'ok: %s session\n' "$kind"
}

main() {
  set -Eeuo pipefail
  local mode="${1:-}"
  shift || true
  case "$mode" in
    install) install_main "$@" ;;
    verify) verify_main "$@" ;;
    session) session_main "$@" ;;
    *) fail "usage: pkg-smoke.sh install|verify|session ..." ;;
  esac
}

if [ "${BASH_SOURCE[0]}" = "$0" ]; then
  main "$@"
fi
