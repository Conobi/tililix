"""Tililix subprocess and D-Bus action driver."""

import itertools
import os
import signal
import subprocess
import tempfile
import time

import gi
gi.require_version("Gio", "2.0")
from gi.repository import Gio, GLib

from .actions import send_keys, type_text

# Exported by scripts/ui-test.sh, and nowhere else, once it has started a
# private Xvfb: the same opt-in the Rust display tests demand
# (crates/tililix-gtk/src/test_display.rs).
OPT_IN_VAR = "TILILIX_TEST_DISPLAY"
REFUSAL = (
    f"{OPT_IN_VAR} is not 1: the UI tests drive real Tililix windows and would open them on "
    "whatever display this shell has. Run them through scripts/ui-test.sh [test_file.py], "
    "which starts a private Xvfb display first."
)


def require_test_display():
    """Raise RuntimeError unless the wrapper vouched for a private display."""
    if os.environ.get(OPT_IN_VAR) != "1":
        raise RuntimeError(REFUSAL)


# The canonical application id; test instances append a unique suffix.
APP_ID = "bi.cono.tililix.Tililix"

# The panes' shell: started without `ENV`, it reads no startup file, so a
# new pane sits at its prompt at once.
PANE_SHELL = "/bin/sh"

_instance_counter = itertools.count()


TEST_CONFIG = """\
default_profile = "default"

[profiles.default]
font_size = 8
"""


def default_config_home(path):
    """Prepare `path` as an XDG_CONFIG_HOME with default settings; returns it as a string.

    The settings are the defaults except a small `font_size`: every pane must keep
    the minimum grid (see `MIN_PANE_COLS` in tililix-core), and at the default 12 pt
    font the 800x600 test window cannot hold the three side-by-side panes some tests
    build. With a config file there, Tililix also skips
    its first-run setup, whose dialog would cover the window.
    """
    config_dir = os.path.join(path, "tililix")
    os.makedirs(config_dir, exist_ok=True)
    with open(os.path.join(config_dir, "config.toml"), "a") as config:
        config.write(TEST_CONFIG)
    return str(path)

# One directory per test run for the instances' stderr, so a crash leaves its
# panic message behind instead of looking like a silent disappearance.
LOG_DIR = os.environ.get("TILILIX_UI_LOG_DIR") or tempfile.mkdtemp(prefix="tililix-ui-")


def _apply(env, extra):
    """Update `env` with `extra`, where a `None` value removes the variable."""
    for key, value in extra.items():
        if value is None:
            env.pop(key, None)
        else:
            env[key] = value


class TililixApp:
    """Manages a Tililix subprocess for testing.

    Every started instance is listed in ``started`` and writes its stderr to
    ``log_path``; the conftest report hook prints the tail on failure.
    ``extra_env`` is applied over the inherited environment; a ``None``
    value removes that variable.
    """

    started = []

    def __init__(self, binary=None):
        self.binary = binary or os.environ.get(
            "TILILIX_BIN", "target/release/tililix"
        )
        instance_id = next(_instance_counter)
        self.app_id = f"{APP_ID}.Test{os.getpid()}i{instance_id}"
        self.process = None
        self._action_group = None
        self._window_action_group = None
        self.window_id = None
        self.extra_env = {}
        self.log_path = os.path.join(LOG_DIR, f"{self.app_id}.log")
        self._log = None

    def start(self, timeout=10.0):
        """Launch Tililix and wait for its D-Bus name to appear.

        Panes run `PANE_SHELL` unless ``extra_env`` names another `SHELL`:
        the developer's own shell would run their startup files, whose
        commands (a prompt theme probing `ls`, a banner) hold the terminal
        for a while, and a pane closed during one asks "Close Pane?"
        instead of closing.

        Refuses (RuntimeError) without the wrapper's display opt-in, so no
        window ever opens on the developer's own session.
        """
        require_test_display()
        env = os.environ.copy()
        env["TILILIX_APP_ID"] = self.app_id
        env["GDK_BACKEND"] = "x11"
        env["SHELL"] = PANE_SHELL
        # The one startup file an interactive POSIX sh reads.
        env.pop("ENV", None)
        _apply(env, self.extra_env)

        self._log = open(self.log_path, "w")
        self.process = subprocess.Popen(
            [self.binary],
            env=env,
            stdout=subprocess.DEVNULL,
            stderr=self._log,
        )
        TililixApp.started.append(self)

        deadline = time.monotonic() + timeout
        bus = Gio.bus_get_sync(Gio.BusType.SESSION, None)
        while time.monotonic() < deadline:
            try:
                result = bus.call_sync(
                    "org.freedesktop.DBus",
                    "/org/freedesktop/DBus",
                    "org.freedesktop.DBus",
                    "NameHasOwner",
                    GLib.Variant("(s)", (self.app_id,)),
                    GLib.VariantType("(b)"),
                    Gio.DBusCallFlags.NONE,
                    1000,
                    None,
                )
                if result.unpack()[0]:
                    path = "/" + self.app_id.replace(".", "/")
                    self._action_group = Gio.DBusActionGroup.get(
                        bus, self.app_id, path
                    )
                    self._window_action_group = Gio.DBusActionGroup.get(
                        bus, self.app_id, path + "/window/1"
                    )
                    self._wait_for_window(deadline)
                    return
            except GLib.Error:
                pass
            time.sleep(0.2)
        raise TimeoutError(
            f"Tililix D-Bus name {self.app_id} did not appear within {timeout}s"
        )

    def _wait_for_window(self, deadline):
        """Wait until the process maps a window, then give it the keyboard focus.

        The D-Bus name is taken before the window maps, and keys sent before
        the window holds the X focus are lost, so `start` returns only once
        both have happened.
        """
        while time.monotonic() < deadline:
            wids = subprocess.run(
                ["xdotool", "search", "--onlyvisible", "--pid", str(self.process.pid)],
                capture_output=True, text=True, timeout=5,
            ).stdout.split()
            if wids:
                self.window_id = self.focus_window()
                return
            time.sleep(0.1)
        raise TimeoutError(f"Tililix {self.app_id} mapped no window")

    def activate_action(self, action_name, parameter=None):
        """Activate a D-Bus-reachable action (win.* or app.*) without waiting for its effect.

        GTK exports the application's actions at the app object path and
        the first window's actions at ``<app path>/window/1``; the prefix
        picks the group. The call goes out on the same bus connection as
        `dump_workspace`'s, so a dump taken afterwards already sees it.
        """
        if self._action_group is None:
            raise RuntimeError("App not started")
        prefix, _, short_name = action_name.rpartition(".")
        group = self._window_action_group if prefix == "win" else self._action_group
        group.activate_action(short_name, parameter)

    def send_keys(self, key_string, delay=0.1):
        """Send keys via xdotool to the focused window.

        Always the XTEST path: xdotool's ``--window`` variant delivers
        synthetic ``XSendEvent`` events, which GTK4 discards, so it never
        reached the app. The test display hosts this app alone, so the
        focused window is its window.
        """
        send_keys(key_string, delay)

    def type_text(self, text, delay=0.1):
        """Type literal text into the focused window (XTEST path, see `send_keys`)."""
        type_text(text, delay)

    def cli(self, *args, env_extra=None):
        """Run the tililix binary against this instance; returns the CompletedProcess.

        `TILILIX_PANE` is dropped so a suite started from inside a Tililix pane
        does not leak that pane into the target. A `None` in `env_extra` removes
        that variable.
        """
        env = os.environ.copy()
        env["TILILIX_APP_ID"] = self.app_id
        env.pop("TILILIX_PANE", None)
        _apply(env, env_extra or {})
        return subprocess.run(
            [self.binary, *args], env=env, capture_output=True, text=True, timeout=10
        )

    def focus_window(self):
        """Give this instance's largest X window the keyboard focus; returns its id.

        The test display has no window manager: when another instance's
        window closes, X reverts the focus to the root window, and this
        window stays inactive until something focuses it again. Keys then
        reach it only while the pointer is over it, and no widget reports
        FOCUSED. The caller waits for the app to notice (AT-SPI state).
        """
        wids = subprocess.run(
            ["xdotool", "search", "--onlyvisible", "--pid", str(self.process.pid)],
            capture_output=True, text=True, timeout=5,
        ).stdout.split()
        assert wids, f"no visible X window for pid {self.process.pid}"

        def area(wid):
            geometry = subprocess.run(
                ["xdotool", "getwindowgeometry", "--shell", wid],
                capture_output=True, text=True, timeout=5,
            ).stdout
            values = dict(line.split("=", 1) for line in geometry.split() if "=" in line)
            return int(values.get("WIDTH", 0)) * int(values.get("HEIGHT", 0))

        wid = max(wids, key=area)
        subprocess.run(["xdotool", "windowfocus", "--sync", wid], check=True, timeout=5)
        return wid

    def run_shell_line(self, line):
        """Type a shell line and press Return in the focused terminal."""
        self.type_text(line)
        self.send_keys("Return")

    def dump_workspace(self, timeout=3.0):
        """Activate app.dump-workspace and return the workspace JSON (TILILIX_DEBUG builds).

        The JSON is the action's state. It is read with a synchronous
        org.gtk.Actions.Describe call: a Gio.DBusActionGroup only learns
        its states when a GLib main loop iterates, and the harness runs none.
        """
        import json
        self.activate_action("app.dump-workspace")
        bus = Gio.bus_get_sync(Gio.BusType.SESSION, None)
        path = "/" + self.app_id.replace(".", "/")
        deadline = time.monotonic() + timeout
        while time.monotonic() < deadline:
            described = bus.call_sync(
                self.app_id, path, "org.gtk.Actions", "Describe",
                GLib.Variant("(s)", ("dump-workspace",)),
                GLib.VariantType("((bgav))"), Gio.DBusCallFlags.NONE, 2000, None,
            ).unpack()[0]
            state = described[2]
            if state and state[0]:
                return json.loads(state[0])
            time.sleep(0.1)
        raise TimeoutError("dump-workspace state never arrived")

    def hold_button(self, x, y, hold=0.8):
        """Press-and-hold the primary button at screen coordinates."""
        subprocess.run(["xdotool", "mousemove", str(x), str(y), "mousedown", "1"], check=True, timeout=5)
        time.sleep(hold)
        subprocess.run(["xdotool", "mouseup", "1"], check=True, timeout=5)
        time.sleep(0.3)

    def stop(self, timeout=5.0):
        """Quit the app gracefully, then force-kill if needed."""
        if self.process is None:
            return
        self.process.send_signal(signal.SIGTERM)
        try:
            self.process.wait(timeout=timeout)
        except subprocess.TimeoutExpired:
            self.process.kill()
            self.process.wait()
        self.process = None
        self._action_group = None
        self._window_action_group = None
        if self._log is not None:
            self._log.close()
            self._log = None

    def log_tail(self, lines=40):
        """The last ``lines`` lines of the instance's stderr, with its exit status."""
        try:
            with open(self.log_path, errors="replace") as f:
                tail = "".join(f.readlines()[-lines:])
        except OSError:
            return ""
        status = "running" if self.is_running else "stopped"
        if self.process is not None and self.process.poll() is not None:
            status = f"exited with {self.process.returncode}"
        return f"[{self.log_path}, {status}]\n{tail}"

    @property
    def is_running(self):
        """Check if the subprocess is still alive."""
        if self.process is None:
            return False
        return self.process.poll() is None
