"""Tililix subprocess and D-Bus action driver."""

import itertools
import os
import signal
import subprocess
import time

import gi
gi.require_version("Gio", "2.0")
from gi.repository import Gio, GLib

from .actions import send_keys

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
        """Activate a D-Bus-reachable action (win.* or app.*)."""
        if self._action_group is None:
            raise RuntimeError("App not started")
        short_name = action_name.split(".", 1)[-1] if "." in action_name else action_name
        self._action_group.activate_action(short_name, parameter)
        time.sleep(0.15)

    def send_keys(self, key_string, delay=0.1):
        """Send keys via xdotool to this app's window."""
        if self.window_id:
            subprocess.run(
                ["xdotool", "key", "--clearmodifiers", "--window", self.window_id, key_string],
                check=True, timeout=5,
            )
            time.sleep(delay)
        else:
            send_keys(key_string, delay)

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

    @property
    def is_running(self):
        """Check if the subprocess is still alive."""
        if self.process is None:
            return False
        return self.process.poll() is None
