"""Key injector for the bench's private X display.

Keys are sent through XTEST, the extension xdotool uses, by way of ctypes
from this long-lived process. Spawning xdotool for each key would add its
start-up time to every latency, and the CPU hog delays that start-up too.
Each injection's CLOCK_MONOTONIC timestamp is taken just before its key
press is sent, and latencies are measured from it. It also clears the X
input focus for the idle scenario (no key is sent then).
"""

import ctypes
import ctypes.util
import time

from .events import Injection, format_injection


def now_us():
    """CLOCK_MONOTONIC in µs: the clock of GLib's monotonic time and of GDK frame timings."""
    return time.clock_gettime_ns(time.CLOCK_MONOTONIC) // 1000


def _lib(name):
    """Loads lib`name`, or explains how to install it."""
    path = ctypes.util.find_library(name)
    if path is None:
        raise RuntimeError(f"lib{name} not found (install: sudo pacman -S lib{name.lower()})")
    return ctypes.CDLL(path)


class Injector:
    """Injects keys into the focused window of $DISPLAY, logging one line per key."""

    def __init__(self, log_path):
        self._x = _lib("X11")
        self._xtst = _lib("Xtst")
        x = self._x
        x.XOpenDisplay.argtypes = [ctypes.c_char_p]
        x.XOpenDisplay.restype = ctypes.c_void_p
        x.XStringToKeysym.argtypes = [ctypes.c_char_p]
        x.XStringToKeysym.restype = ctypes.c_ulong
        x.XKeysymToKeycode.argtypes = [ctypes.c_void_p, ctypes.c_ulong]
        x.XKeysymToKeycode.restype = ctypes.c_ubyte
        x.XFlush.argtypes = [ctypes.c_void_p]
        x.XCloseDisplay.argtypes = [ctypes.c_void_p]
        self._xtst.XTestFakeKeyEvent.argtypes = [
            ctypes.c_void_p,
            ctypes.c_uint,
            ctypes.c_int,
            ctypes.c_ulong,
        ]
        self._dpy = x.XOpenDisplay(None)
        if not self._dpy:
            raise RuntimeError("cannot open the X display named by $DISPLAY")
        self._log = open(log_path, "w")
        self._seq = 0
        self._control = self._keycode("Control_L")

    def __enter__(self):
        return self

    def __exit__(self, *exc):
        self.close()

    def close(self):
        """Closes the display and writes the log out."""
        if self._dpy:
            self._x.XCloseDisplay(self._dpy)
            self._dpy = None
        self._log.close()

    def _keycode(self, keysym_name):
        """The display's keycode for an X keysym name such as 'a' or 'Return'."""
        code = self._x.XKeysymToKeycode(self._dpy, self._x.XStringToKeysym(keysym_name.encode()))
        if code == 0:
            raise RuntimeError(f"no keycode for {keysym_name!r} on this display")
        return code

    def _send(self, code, pressed):
        """Queues one press or release; nothing reaches the server before XFlush."""
        self._xtst.XTestFakeKeyEvent(self._dpy, code, int(pressed), 0)

    def _logged_tap(self, kind, char, code):
        """Press and release `code`; the timestamp precedes the press."""
        self._seq += 1
        t = now_us()
        self._send(code, True)
        self._send(code, False)
        self._x.XFlush(self._dpy)
        self._log.write(format_injection(Injection(t, self._seq, kind, char)))

    def key(self, char):
        """Types one measured letter a–z."""
        if len(char) != 1 or not "a" <= char <= "z":
            raise ValueError(f"only letters a–z are measured, got {char!r}")
        self._logged_tap("key", char, self._keycode(char))

    def ctrl_c(self):
        """Ctrl+C, measured from the C press; Control goes down first."""
        self._send(self._control, True)
        self._logged_tap("ctrl-c", "", self._keycode("c"))
        self._send(self._control, False)
        self._x.XFlush(self._dpy)

    def setup(self, char):
        """Types one character of a scenario's command ('\\r' is Return); logged, never measured."""
        if char == "\r":
            self._logged_tap("setup", "", self._keycode("Return"))
        else:
            self._logged_tap("setup", char, self._keycode(char))

    def timeout(self):
        """Logs that the prompt did not come back before the deadline; sends no key."""
        self._seq += 1
        self._log.write(format_injection(Injection(now_us(), self._seq, "timeout", "")))


NO_FOCUS = 0  # X11 `None`; PointerRoot is 1.
REVERT_TO_NONE = 0
CURRENT_TIME = 0


def _x11():
    """libX11 with the prototypes the focus helpers need."""
    x = _lib("X11")
    x.XOpenDisplay.argtypes = [ctypes.c_char_p]
    x.XOpenDisplay.restype = ctypes.c_void_p
    x.XSetInputFocus.argtypes = [ctypes.c_void_p, ctypes.c_ulong, ctypes.c_int, ctypes.c_ulong]
    x.XGetInputFocus.argtypes = [
        ctypes.c_void_p, ctypes.POINTER(ctypes.c_ulong), ctypes.POINTER(ctypes.c_int),
    ]
    x.XSync.argtypes = [ctypes.c_void_p, ctypes.c_int]
    x.XCloseDisplay.argtypes = [ctypes.c_void_p]
    return x


def _display(x):
    """Opens $DISPLAY."""
    dpy = x.XOpenDisplay(None)
    if not dpy:
        raise RuntimeError("cannot open the X display named by $DISPLAY")
    return dpy


def input_focus(x=None):
    """The window holding the X input focus: NO_FOCUS, PointerRoot (1) or a window id."""
    x = x or _x11()
    dpy = _display(x)
    try:
        focus, revert_to = ctypes.c_ulong(), ctypes.c_int()
        x.XGetInputFocus(dpy, ctypes.byref(focus), ctypes.byref(revert_to))
        return focus.value
    finally:
        x.XCloseDisplay(dpy)


def unfocus(x=None):
    """Gives the X input focus to no window, so every toplevel turns inactive and
    its panes count as unfocused. The bench display has no window manager, so
    nothing gives the focus back. True once the server reports no focus."""
    x = x or _x11()
    dpy = _display(x)
    try:
        x.XSetInputFocus(dpy, NO_FOCUS, REVERT_TO_NONE, CURRENT_TIME)
        x.XSync(dpy, 0)
    finally:
        x.XCloseDisplay(dpy)
    return input_focus(x) == NO_FOCUS
