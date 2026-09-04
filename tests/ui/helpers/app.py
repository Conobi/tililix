"""Tililix subprocess and D-Bus action driver."""

import itertools
import os
import signal
import subprocess
import time

import gi
gi.require_version("Gio", "2.0")
from gi.repository import Gio, GLib

from .actions import send_keys, type_text

_instance_counter = itertools.count()


class TililixApp:
    """Manages a Tililix subprocess for testing."""

    def __init__(self, binary=None):
        self.binary = binary or os.environ.get(
            "TILILIX_BIN", "target/release/tililix"
        )
        instance_id = next(_instance_counter)
        self.app_id = f"dev.tililix.Tililix.Test{os.getpid()}i{instance_id}"
        self.process = None
        self._action_group = None
        self._window_action_group = None
        self.window_id = None
        self.extra_env = {}

    def start(self, timeout=10.0):
        """Launch Tililix and wait for its D-Bus name to appear."""
        env = os.environ.copy()
        env["TILILIX_APP_ID"] = self.app_id
        env["GDK_BACKEND"] = "x11"
        env.update(self.extra_env)

        self.process = subprocess.Popen(
            [self.binary],
            env=env,
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
        )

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
                    time.sleep(0.5)
                    result = subprocess.run(
                        ["xdotool", "search", "--pid", str(self.process.pid),
                         "--name", "tililix"],
                        capture_output=True, text=True, timeout=5,
                    )
                    wids = result.stdout.strip().split()
                    if wids:
                        self.window_id = wids[0]
                    return
            except GLib.Error:
                pass
            time.sleep(0.2)
        raise TimeoutError(
            f"Tililix D-Bus name {self.app_id} did not appear within {timeout}s"
        )

    def activate_action(self, action_name, parameter=None):
        """Activate a D-Bus-reachable action (win.* or app.*).

        GTK exports the application's actions at the app object path and
        the first window's actions at ``<app path>/window/1``; the prefix
        picks the group.
        """
        if self._action_group is None:
            raise RuntimeError("App not started")
        prefix, _, short_name = action_name.rpartition(".")
        group = self._window_action_group if prefix == "win" else self._action_group
        group.activate_action(short_name, parameter)
        time.sleep(0.15)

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

    @property
    def is_running(self):
        """Check if the subprocess is still alive."""
        if self.process is None:
            return False
        return self.process.poll() is None
