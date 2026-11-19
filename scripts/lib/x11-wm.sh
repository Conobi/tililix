#!/bin/sh
# Window manager, compositor and GL-backend options of the display-test wrappers.
# POSIX sh on purpose: sourced by bash (gtk-test.sh) and by dash (the inner script of
# ui-test.sh). Nothing here is run on its own.
#
# The wrappers own a private Xvfb; every function that starts something expects
# DISPLAY to name it. Both helpers are disposable test fixtures: they are killed,
# not asked to quit.

X11_WM_DIR=""
X11_WM_PID=""
X11_PICOM_PID=""

# x11_opts_validate <wm> <compositor> <gl>: each may be empty; 2 and a message on a bad value.
x11_opts_validate() {
  case "$1" in "" | openbox) ;; *)
    echo "x11: --wm takes 'openbox', got '$1'." >&2
    return 2
    ;;
  esac
  case "$2" in "" | picom) ;; *)
    echo "x11: --compositor takes 'picom', got '$2'." >&2
    return 2
    ;;
  esac
  case "$3" in "" | glx | egl) ;; *)
    echo "x11: --gl takes 'glx' or 'egl', got '$3'." >&2
    return 2
    ;;
  esac
}

# x11_wm_check <wm> <compositor>: 2 and the package to install when a needed tool is missing.
x11_wm_check() {
  if [ -n "$1" ]; then
    command -v openbox >/dev/null 2>&1 || {
      echo "x11: openbox not found (install openbox)." >&2
      return 2
    }
    command -v xdotool >/dev/null 2>&1 || {
      echo "x11: xdotool not found (install xdotool)." >&2
      return 2
    }
  fi
  if [ -n "$2" ]; then
    command -v picom >/dev/null 2>&1 || {
      echo "x11: picom not found (install picom)." >&2
      return 2
    }
  fi
}

# x11_wm_fail <message> <log>: reports, shows the log's end, and tears down what started.
x11_wm_fail() {
  echo "x11: $1" >&2
  tail -n 20 "$2" 2>/dev/null | sed 's/^/      /' >&2
  x11_wm_stop
}

# x11_wm_start <wm> <compositor>: starts openbox, then picom when asked, on $DISPLAY and
# returns once each is ready (10 s at most). Sets X11_WM_PID and X11_PICOM_PID.
#
# openbox's --startup script writes to a FIFO that is read here, so readiness is an event.
# picom's -b forks only after it owns the compositing selection. Its xrender backend
# needs no GL, which is what Xvfb offers.
x11_wm_start() {
  [ -n "$1" ] || return 0
  X11_WM_DIR="$(mktemp -d)" || return 2
  _fifo="$X11_WM_DIR/ready"
  mkfifo "$_fifo" || return 2
  # The FIFO path travels in the environment, never in command text, so it may hold spaces.
  X11_READY_FIFO="$_fifo" openbox --sm-disable \
    --startup "timeout 15 sh -c 'echo ready >\"\$X11_READY_FIFO\"'" \
    >"$X11_WM_DIR/openbox.log" 2>&1 &
  X11_WM_PID=$!
  if ! timeout 10 head -n 1 "$_fifo" >/dev/null 2>&1; then
    x11_wm_fail "openbox was not ready within 10 s" "$X11_WM_DIR/openbox.log"
    return 2
  fi
  [ -n "$2" ] || return 0
  printf 'backend = "xrender";\nvsync = false;\nshadow = false;\nfading = false;\n' \
    >"$X11_WM_DIR/picom.conf"
  if ! timeout 10 picom -b --config "$X11_WM_DIR/picom.conf" \
    --write-pid-path "$X11_WM_DIR/picom.pid" >"$X11_WM_DIR/picom.log" 2>&1; then
    x11_wm_fail "picom did not start (does this Xvfb have the Composite extension?)" "$X11_WM_DIR/picom.log"
    return 2
  fi
  X11_PICOM_PID="$(cat "$X11_WM_DIR/picom.pid" 2>/dev/null || true)"
  if [ -z "$X11_PICOM_PID" ]; then
    x11_wm_fail "picom started but wrote no pid file, so it could not be stopped" "$X11_WM_DIR/picom.log"
    return 2
  fi
}

# x11_wm_stop: kills what x11_wm_start started and removes its scratch directory. Idempotent.
x11_wm_stop() {
  [ -z "$X11_PICOM_PID" ] || kill -KILL "$X11_PICOM_PID" 2>/dev/null || true
  if [ -n "$X11_WM_PID" ]; then
    kill -KILL "$X11_WM_PID" 2>/dev/null || true
    # A killed child is reaped at once; this cannot block.
    wait "$X11_WM_PID" 2>/dev/null || true
  fi
  [ -z "$X11_WM_DIR" ] || rm -rf "$X11_WM_DIR"
  X11_WM_DIR=""
  X11_WM_PID=""
  X11_PICOM_PID=""
}

# x11_gl_refused_cleanly <status> <log>: true when a test binary that could not get GL
# panicked with the app's own alert text (status 101) rather than crashed, hung or failed
# for another reason.
x11_gl_refused_cleanly() {
  [ "$1" -eq 101 ] && grep -q "Tililix needs OpenGL 3.3 or OpenGL ES 3.0" "$2" 2>/dev/null
}

# x11_gl_pin <glx|egl|>: makes GDK use only that GL backend by disabling the other
# (GDK_DISABLE=egl leaves GLX, GDK_DISABLE=glx leaves EGL); exports nothing when empty.
x11_gl_pin() {
  case "$1" in
    glx) GDK_DISABLE=egl ;;
    egl) GDK_DISABLE=glx ;;
    *) return 0 ;;
  esac
  export GDK_DISABLE
}
