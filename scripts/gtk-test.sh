#!/usr/bin/env bash
# Runs the display-gated Rust tests of tililix-gtk on a private Xvfb display.
#
# These tests are #[ignore]d and refuse to run without TILILIX_TEST_DISPLAY=1,
# which only this script and scripts/ui-test.sh export — and only after they
# have created a display of their own. That is deliberate: run bare, they used
# to inherit the developer's DISPLAY and open real windows on their desktop.
#
# gtk4::init() binds GTK to the calling thread and cannot be undone, so the
# tests cannot share a process: every test is run alone, in its own cargo
# invocation, by exact name. Names are discovered from the binaries rather than
# hardcoded, so a new #[ignore]d test is picked up automatically.
#
# Every test runs under a time limit (120 s by default). A test that exceeds it
# gets TERM, then KILL after a grace period, for its whole process group, and is
# reported as a failure naming it (a test killed by someone else is a plain failure),
# so a hung test can no longer stall the run or outlive it. Ctrl-C or SIGTERM
# kills the running test's process tree and the Xvfb too.
#
# Usage:
#   scripts/gtk-test.sh                         # every display-gated test
#   scripts/gtk-test.sh <filter>                # only tests whose name contains <filter>
#   scripts/gtk-test.sh --timeout 300 <filter>  # per-test limit in seconds
#   GTK_TEST_TIMEOUT=300 scripts/gtk-test.sh    # same, from the environment
#   scripts/gtk-test.sh --wm openbox            # the x11_wm_* and x11_nocomp_* tests, under openbox
#   scripts/gtk-test.sh --compositor picom      # the x11_wm_* and x11_comp_* tests, openbox + picom
#   scripts/gtk-test.sh --gl glx|egl            # the whole suite with GDK_DISABLE=egl / glx (GDK then has one GL backend)
#   (with --wm and no filter only the x11_* mode tests run; a filter picks from every test)
set -euo pipefail

# Pinned to English: the developer's locale must change neither Tililix's
# text nor GTK's, since the tests look widgets up by their English labels.
export LC_ALL=C.UTF-8
unset LANGUAGE
# Likewise the login shell: panes started without a profile shell run $SHELL,
# and a prompt that sets the terminal title (zsh, fish) overwrites the titles
# the tests set and then read back.
export SHELL=/bin/sh

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
TEST_TIMEOUT="${GTK_TEST_TIMEOUT:-120}"
# The limit is the script's own setting: the tests it starts never see it.
unset GTK_TEST_TIMEOUT
WM=""
COMP=""
GL_BACKEND=""
while [ $# -gt 0 ]; do
  case "$1" in
    --timeout | --wm | --compositor | --gl)
      [ $# -ge 2 ] || {
        echo "gtk-test: $1 needs a value." >&2
        exit 2
      }
      case "$1" in
        --timeout) TEST_TIMEOUT="$2" ;;
        --wm) WM="$2" ;;
        --compositor) COMP="$2" ;;
        --gl) GL_BACKEND="$2" ;;
      esac
      shift 2
      ;;
    *) break ;;
  esac
done
[[ "$TEST_TIMEOUT" =~ ^[1-9][0-9]*$ ]] || {
  echo "gtk-test: the time limit must be a whole number of seconds." >&2
  exit 2
}
# shellcheck source=lib/x11-wm.sh
. "$ROOT/scripts/lib/x11-wm.sh"
# A compositor needs a window manager to run beside; openbox is the only one.
if [ -n "$COMP" ] && [ -z "$WM" ]; then WM=openbox; fi
x11_opts_validate "$WM" "$COMP" "$GL_BACKEND" || exit 2
x11_wm_check "$WM" "$COMP" || exit 2
FILTER="${1:-}"

# Zig 0.17.x; libghostty-vt's build.zig.zon requires 0.17.0.
ZIG_DIR="${ZIG_DIR:-$HOME/.local/zig-$(uname -m)-linux-0.17.1}"
if [ -x "$ZIG_DIR/zig" ]; then
  export ZIG_PATH="$ZIG_DIR/zig"
  export PATH="$ZIG_DIR:$PATH"
fi
command -v zig >/dev/null 2>&1 || {
  echo "gtk-test: zig not found. Set ZIG_DIR to your Zig 0.17 directory." >&2
  exit 2
}
command -v Xvfb >/dev/null 2>&1 || {
  echo "gtk-test: Xvfb not found (install xorg-server-xvfb)." >&2
  exit 2
}

# A private display, never the session's. Xvfb claims a free number itself and
# reports it on -displayfd, so a concurrent run cannot land on the same display
# (picking a number from lock files first could: the loser's Xvfb exited and
# its tests ran on the winner's screen).
# Its output is kept so that a display server dying mid-run (every later test
# then fails at once) leaves evidence.
DISPLAY_FILE="$(mktemp)"
XVFB_LOG="$(mktemp)"
Xvfb -displayfd 3 -screen 0 1280x800x24 -nolisten tcp 3>"$DISPLAY_FILE" >"$XVFB_LOG" 2>&1 &
XVFB_PID=$!
# The test being run, as the leader of its own process group (`timeout` makes
# itself one), or empty between tests.
CURRENT_PID=""

# Seconds a process group gets to leave on TERM before it is killed.
GRACE=5

# Kills the running test's whole group, then every descendant still alive
# (a test child that left the group through setsid). TERM first, KILL after GRACE.
kill_current() {
  [ -n "$CURRENT_PID" ] || return 0
  local pids
  pids="$CURRENT_PID $(pgrep -P "$CURRENT_PID" 2>/dev/null | tr '\n' ' ')"
  kill -TERM -- "-$CURRENT_PID" 2>/dev/null || true
  # shellcheck disable=SC2086
  kill -TERM $pids 2>/dev/null || true
  # Returns as soon as the leader is gone, at the latest after GRACE seconds.
  timeout "$GRACE" tail --pid="$CURRENT_PID" -f /dev/null 2>/dev/null || true
  # SIGKILL cannot be handled, so a test that ignores TERM still goes.
  kill -KILL -- "-$CURRENT_PID" 2>/dev/null || true
  # shellcheck disable=SC2086
  kill -KILL $pids 2>/dev/null || true
  wait "$CURRENT_PID" 2>/dev/null || true
  CURRENT_PID=""
}

cleanup() {
  x11_wm_stop
  kill_current
  kill "$XVFB_PID" 2>/dev/null || true
  rm -f "$DISPLAY_FILE" "$XVFB_LOG"
}
trap cleanup EXIT
trap 'echo "gtk-test: interrupted." >&2; exit 130' INT
trap 'echo "gtk-test: terminated." >&2; exit 143' TERM

# run_limited <log> <command...>: runs the command under the time limit with
# its output in <log>; returns its status, or 124 when the limit killed it.
# `timeout` itself answers 124 when TERM was enough and 137 when it had to KILL
# after the grace period; a 137 before the limit passed is someone else's kill
# (the OOM killer, a stray `kill -9`) and stays 137.
# It runs in the background and is waited for, because bash defers traps
# while a foreground command runs; the traps above must act at once.
run_limited() {
  local log="$1"
  shift
  local rc=0
  local began=$SECONDS
  timeout --kill-after="$GRACE" "$TEST_TIMEOUT" "$@" >"$log" 2>&1 &
  CURRENT_PID=$!
  wait "$CURRENT_PID" || rc=$?
  CURRENT_PID=""
  if [ "$rc" -eq 137 ] && [ $((SECONDS - began)) -ge "$TEST_TIMEOUT" ]; then
    rc=124
  fi
  return "$rc"
}

# Prints whether Xvfb is gone and the end of its log; called on failure.
xvfb_report() {
  if ! kill -0 "$XVFB_PID" 2>/dev/null; then
    local status=0
    wait "$XVFB_PID" 2>/dev/null || status=$?
    echo "gtk-test: Xvfb exited (status $status)." >&2
  fi
  echo "gtk-test: last lines of the Xvfb log:" >&2
  tail -n 40 "$XVFB_LOG" | sed 's/^/      /' >&2
}

for _ in $(seq 1 50); do
  [ -s "$DISPLAY_FILE" ] && break
  sleep 0.1
done
DISPLAY_NUM="$(tr -d '[:space:]' <"$DISPLAY_FILE")"
[ -n "$DISPLAY_NUM" ] || {
  echo "gtk-test: Xvfb failed to start." >&2
  xvfb_report
  exit 2
}

export DISPLAY=":$DISPLAY_NUM"
export GDK_BACKEND=x11
export TILILIX_TEST_DISPLAY=1
# Mesa's software rasteriser: deterministic, and present wherever Mesa is.
export LIBGL_ALWAYS_SOFTWARE=1
x11_gl_pin "$GL_BACKEND"
x11_wm_start "$WM" "$COMP" || exit 2

cd "$ROOT"

# Build once, outside the per-test loop, so failures below are test failures.
cargo test -p tililix-gtk --lib --bins --no-run --quiet

# Tililix refuses to start without OpenGL, so every display test needs GL on
# this Xvfb. Check it once, before any test runs.
GL_LOG="$(mktemp)"
gl_rc=0
run_limited "$GL_LOG" cargo test -p tililix-gtk --bins --quiet -- --ignored --exact \
  --test-threads=1 --nocapture gl_context::tests::xvfb_has_gl || gl_rc=$?
if [ "$gl_rc" -ne 0 ]; then
  if [ -n "$GL_BACKEND" ] && x11_gl_refused_cleanly "$gl_rc" "$GL_LOG"; then
    echo "gtk-test: gl-$GL_BACKEND gives no usable GL on this Xvfb; the app must refuse it with its alert and exit 1:"
    sed -n '1,5p' "$GL_LOG" | sed 's/^/      /'
    alert_rc=0
    run_limited "$GL_LOG" cargo test -p tililix-gtk --bins --quiet -- --ignored --exact \
      --test-threads=1 gl_context::tests::gl_unavailable_alert_exits_1 || alert_rc=$?
    if [ "$alert_rc" -ne 0 ]; then
      echo "gtk-test: the alert-and-exit-1 check failed (status $alert_rc)." >&2
      sed -n '1,30p' "$GL_LOG" | sed 's/^/      /' >&2
      rm -f "$GL_LOG"
      exit 1
    fi
    rm -f "$GL_LOG"
    echo "gtk-test: gl-$GL_BACKEND: clean refusal, alert-and-exit-1 verified (suite not run: no GL)."
    exit 0
  fi
  if [ "$gl_rc" -eq 124 ]; then
    echo "gtk-test: the OpenGL check exceeded ${TEST_TIMEOUT}s and was killed" >&2
  else
    echo "gtk-test: no OpenGL 3.3 / GLES 3.0 on the private Xvfb (install mesa), or the check failed (status $gl_rc)" >&2
  fi
  sed -n '1,30p' "$GL_LOG" | sed 's/^/      /' >&2
  rm -f "$GL_LOG"
  exit 2
fi
# The backend GDK really used, as the preflight test reports it.
echo "gtk-test: $(grep -m1 '^xvfb_has_gl:' "$GL_LOG" || echo 'xvfb_has_gl: backend unknown')"
rm -f "$GL_LOG"

# Whether a test name belongs to one of the window-manager modes.
is_mode_test() {
  case "$1" in *::x11_wm_* | *::x11_nocomp_* | *::x11_comp_*) return 0 ;; *) return 1 ;; esac
}
# Whether the mode this run was started in provides what a mode test needs.
x11_mode_allows() {
  case "$1" in
    *::x11_nocomp_*) [ "$WM" = openbox ] && [ -z "$COMP" ] ;;
    *::x11_comp_*) [ -n "$COMP" ] ;;
    *::x11_wm_*) [ -n "$WM" ] ;;
  esac
}
mode_skipped=0

# Discover the ignored tests per target: --list prints "path::to::name: test".
declare -a TARGETS=(--lib --bins)
declare -a RUN_TARGET=()
declare -a RUN_NAME=()
for target in "${TARGETS[@]}"; do
  while read -r name; do
    [ -n "$name" ] || continue
    # The D-Bus tests need a private bus, and the system rtkit test is
    # opt-in: scripts/bus-test.sh runs them.
    [[ "$name" == *bus_tests::* || "$name" == *system_rtkit* ]] && continue
    # Minutes in release and far past the time limit in debug; it needs no
    # display, so run it by hand with `cargo test --release -- --ignored`.
    [[ "$name" == *the_full_key_cross_product_matches_the_reference ]] && continue
    # Already run above, before every other test.
    [[ "$name" == gl_context::tests::xvfb_has_gl ]] && continue
    if is_mode_test "$name"; then
      x11_mode_allows "$name" || {
        mode_skipped=$((mode_skipped + 1))
        continue
      }
    elif [ -n "$WM" ] && [ -z "$FILTER" ]; then
      # A window manager changes geometry and focus for every test written for a bare Xvfb.
      continue
    fi
    if [ -n "$FILTER" ] && [[ "$name" != *"$FILTER"* ]]; then
      continue
    fi
    RUN_TARGET+=("$target")
    RUN_NAME+=("$name")
  done < <(cargo test -p tililix-gtk "$target" --quiet -- --ignored --list 2>/dev/null |
    sed -n 's/^\(.*\): test$/\1/p')
done
[ "$mode_skipped" -eq 0 ] ||
  echo "gtk-test: $mode_skipped window-manager tests skipped (they need --wm openbox, or --compositor picom)."

total=${#RUN_NAME[@]}
if [ "$total" -eq 0 ]; then
  echo "gtk-test: no display-gated tests matched${FILTER:+ filter '$FILTER'}." >&2
  exit 1
fi

LOG_DIR="$(mktemp -d)"
trap 'cleanup; rm -rf "$LOG_DIR"' EXIT

failed=()
for i in $(seq 0 $((total - 1))); do
  target="${RUN_TARGET[$i]}"
  name="${RUN_NAME[$i]}"
  log="$LOG_DIR/$i.log"
  printf '  [%d/%d] %s %s ... ' "$((i + 1))" "$total" "$target" "$name"
  rc=0
  started=$(date +%s.%N)
  run_limited "$log" cargo test -p tililix-gtk "$target" --quiet -- \
    --ignored --exact --test-threads=1 "$name" || rc=$?
  took=$(awk -v a="$started" -v b="$(date +%s.%N)" 'BEGIN { printf "%.1fs", b - a }')
  if [ "$rc" -eq 0 ]; then
    echo "ok ($took)"
  else
    if [ "$rc" -eq 124 ]; then
      echo "TIMED OUT after ${TEST_TIMEOUT}s"
    elif [ "$rc" -eq 137 ]; then
      echo "FAILED (killed by SIGKILL before the limit; not a timeout)"
    else
      echo FAILED
    fi
    sed -n '1,40p' "$log" | sed 's/^/      /'
    kill -0 "$XVFB_PID" 2>/dev/null || echo "      (Xvfb is no longer running)"
    failed+=("cargo test -p tililix-gtk $target -- --ignored --exact $name")
  fi
done

echo
echo "gtk-test: $((total - ${#failed[@]}))/$total passed on DISPLAY=$DISPLAY${WM:+ wm=$WM}${COMP:+ compositor=$COMP}${GL_BACKEND:+ gl=$GL_BACKEND}"
if [ ${#failed[@]} -gt 0 ]; then
  echo "failed:"
  for f in "${failed[@]}"; do
    echo "  $f"
  done
  echo "(re-run any of the above under this script's environment)"
  xvfb_report
  exit 1
fi
