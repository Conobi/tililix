"""Readers and writers for a bench run's two logs.

A bench build of Tililix writes the app log; tililix_core::bench fixes its
format. injector.Injector writes the injection log. Both stamp
CLOCK_MONOTONIC microseconds, so their times compare directly.
"""

import errno
import os
import stat
from dataclasses import dataclass, field

# Integer fields of each app event, in line order.
FIELDS = {
    "key": ("t", "pane", "keyval"),
    "ptyw": ("t", "pane", "len"),
    "echo": ("t", "pane", "idx"),
    "marker": ("t", "pane"),
    "frame": ("t", "pane", "counter", "echo"),
    "present": ("t", "pane", "counter"),
    "queue": ("t", "pane", "hwm", "dropped"),
}
# Keys of a `framestats` line after `pane=`: per-pane sums written once, at exit.
FRAMESTATS_KEYS = (
    "frames",
    "cpu_us",
    "draws",
    "rows",
    "rebuilt",
    "up_atlas",
    "up_inst",
    "up_img",
    "tex_alloc",
    "growths",
    "resets",
    "raster",
    "hits",
    "misses",
)
# Keys of a `paint` line after `t=`: one per frame-clock paint phase on the main thread, µs
# (wall, thread CPU, run-queue delay) for the whole phase, the panes' draws and the
# `Presenter::frame` calls within them, then the call and rendered-frame counts, then the
# draw-lock figures since start-up: draw waits, their total ns, draw lock attempts and skips.
# Builds older than the draw-lock counters write none of PAINT_LOCK_KEYS; they parse as None.
PAINT_LOCK_KEYS = ("draw_waits", "draw_wait_ns", "draw_attempts", "draw_skips")
PAINT_KEYS = (
    "wall", "cpu", "rq", "draw_wall", "draw_cpu", "draw_rq", "ours_wall", "ours_cpu", "ours_rq", "calls", "renders",
    *PAINT_LOCK_KEYS,
)
# Keys of a `drawlock` line after `pane=`: one per pane at the final flush, summing its draws'
# terminal-lock attempts. A `boosts` line carries `ok` and `refused` (parse-thread boosts).
DRAWLOCK_KEYS = ("attempts", "skipped", "blocked", "max_consecutive_skips")
# Keys of a `pacing` line after `pane=`, and of a `pacer` line after its required `window=`.
PACING_KEYS = ("now", "deferred", "fired", "animate")
PACER_KEYS = ("ticks", "fires")
# Values of a `queue` line's `kind`; the event stores it as values["queue"].
QUEUE_KINDS = ("reply", "events")
# "timeout" is no key: the runner gave up waiting for the prompt after the last Ctrl+C.
INJECTION_KINDS = ("key", "ctrl-c", "setup", "timeout")


class LogError(ValueError):
    """A log the kit cannot read; the run is invalid."""


@dataclass(frozen=True)
class Event:
    """One app event; `values` holds its fields other than `t` and `pane`."""

    kind: str
    t: int
    pane: int
    values: dict = field(default_factory=dict)


@dataclass(frozen=True)
class LockHist:
    """A lock-wait histogram: bucket 0 counts waits under 1 µs, bucket k waits in [2^(k-1), 2^k) µs.
    `count` and `sum_ns` (every wait, ns) are None in logs written before they existed."""

    site: str
    max_us: int
    buckets: tuple
    count: int | None = None
    sum_ns: int | None = None


@dataclass
class AppLog:
    """A parsed app log."""

    pid: int
    events: list
    lockhists: dict
    # {pane: {key: sum}} from the `framestats` lines.
    framestats: dict = field(default_factory=dict)
    # One {"t": µs, key: value} per `paint` line, in log order.
    paints: list = field(default_factory=list)
    # {pane: {key: count}} from the `drawlock` lines.
    drawlocks: dict = field(default_factory=dict)
    # {"ok": n, "refused": n} from the `boosts` line; None without one.
    boosts: dict | None = None
    # {pane: {key: count}} from the `pacing` lines; one {"window": id, key: count} per
    # `pacer` line, in log order.
    pacing: dict = field(default_factory=dict)
    pacers: list = field(default_factory=list)

    def of(self, kind, pane=None):
        """Events of `kind` in log order; only `pane`'s when given."""
        return [e for e in self.events if e.kind == kind and (pane is None or e.pane == pane)]


@dataclass(frozen=True)
class Injection:
    """One injected key; `char` is the typed letter, empty for Ctrl+C and Return."""

    t: int
    seq: int
    kind: str
    char: str


def _split(line, lineno):
    """(first word, {name: raw value}) of a space-separated `name=value` line."""
    kind, *pairs = line.split(" ")
    fields = {}
    for pair in pairs:
        name, sep, value = pair.partition("=")
        if not sep:
            raise LogError(f"line {lineno}: {pair!r} is not name=value")
        fields[name] = value
    return kind, fields


def _int(fields, name, lineno, base=10):
    """Field `name` as an integer; a missing or non-numeric field is a LogError."""
    if name not in fields:
        raise LogError(f"line {lineno}: missing {name}")
    try:
        return int(fields[name], base)
    except ValueError:
        raise LogError(f"line {lineno}: {name}={fields[name]!r} is not a number") from None


def _lines(text):
    """The lines of a log whose writer exited cleanly (the text ends in a newline)."""
    if text and not text.endswith("\n"):
        raise LogError("the last line is incomplete: the writer did not exit cleanly")
    return text.splitlines()


def _lockhist(fields, lineno):
    """A `lockhist` line's histogram."""
    if "site" not in fields:
        raise LogError(f"line {lineno}: missing site")
    try:
        buckets = tuple(int(n) for n in fields.get("buckets", "").split(","))
    except ValueError:
        raise LogError(f"line {lineno}: buckets={fields.get('buckets')!r} is not a list of counts") from None
    optional = lambda name: _int(fields, name, lineno) if name in fields else None
    return LockHist(fields["site"], _int(fields, "max", lineno), buckets, optional("count"), optional("sum_ns"))


def _paint(fields, lineno):
    """A `paint` line's figures; the draw-lock counters are all present or all None (an older build)."""
    absent = not any(name in fields for name in PAINT_LOCK_KEYS)
    return {
        name: None if absent and name in PAINT_LOCK_KEYS else _int(fields, name, lineno)
        for name in ("t", *PAINT_KEYS)
    }


def open_owned(path, uid=None):
    """Opens a log for binary reading, refusing what another user could plant at
    its path in a shared temp directory: a symlink (O_NOFOLLOW), a FIFO or other
    non-regular file (O_NONBLOCK keeps the open from hanging on it), or a file
    not owned by `uid` (default: ours).

    Raises FileNotFoundError when nothing is there, LogError when refused.
    """
    uid = os.getuid() if uid is None else uid
    try:
        fd = os.open(path, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK | os.O_CLOEXEC)
    except OSError as e:
        if e.errno == errno.ELOOP:
            raise LogError(f"refusing {path}: it is a symlink") from None
        raise
    info = os.fstat(fd)
    problem = None
    if not stat.S_ISREG(info.st_mode):
        problem = "it is not a regular file"
    elif info.st_uid != uid:
        problem = f"it is owned by uid {info.st_uid}, not {uid}"
    if problem is not None:
        os.close(fd)
        raise LogError(f"refusing {path}: {problem}")
    return os.fdopen(fd, "rb")


def parse_app_log(text, pid=None):
    """Parses an app log; raises LogError on a missing header, an unknown event or a malformed line.

    When `pid` is given, the header must name it: a log another process wrote is refused.
    """
    lines = _lines(text)
    if not lines or not lines[0].startswith("bench v=1 "):
        raise LogError("not a bench log: missing 'bench v=1' header")
    _, header = _split(lines[0], 1)
    log = AppLog(pid=_int(header, "pid", 1), events=[], lockhists={})
    if pid is not None and log.pid != pid:
        raise LogError(f"refusing the bench log: its header says pid={log.pid}, the launched process is {pid}")
    for lineno, line in enumerate(lines[1:], start=2):
        kind, fields = _split(line, lineno)
        if kind == "lockhist":
            hist = _lockhist(fields, lineno)
            log.lockhists[hist.site] = hist
            continue
        if kind == "framestats":
            pane = _int(fields, "pane", lineno)
            log.framestats[pane] = {name: _int(fields, name, lineno) for name in FRAMESTATS_KEYS}
            continue
        if kind == "paint":
            log.paints.append(_paint(fields, lineno))
            continue
        if kind == "drawlock":
            pane = _int(fields, "pane", lineno)
            log.drawlocks[pane] = {name: _int(fields, name, lineno) for name in DRAWLOCK_KEYS}
            continue
        if kind == "boosts":
            log.boosts = {name: _int(fields, name, lineno) for name in ("ok", "refused")}
            continue
        if kind == "pacing":
            pane = _int(fields, "pane", lineno)
            log.pacing[pane] = {name: _int(fields, name, lineno) for name in PACING_KEYS}
            continue
        if kind == "pacer":
            window = _int(fields, "window", lineno)
            log.pacers.append({"window": window, **{name: _int(fields, name, lineno) for name in PACER_KEYS}})
            continue
        if kind not in FIELDS:
            raise LogError(f"line {lineno}: unknown event {kind!r}")
        values = {name: _int(fields, name, lineno) for name in FIELDS[kind]}
        if kind == "ptyw":
            values["b0"] = _int(fields, "b0", lineno, base=16)
        if kind == "echo":
            byte = fields.get("byte", "")
            if len(byte) != 1:
                raise LogError(f"line {lineno}: byte={byte!r} is not one character")
            values["byte"] = byte
        if kind == "queue":
            queue = fields.get("kind")
            if queue not in QUEUE_KINDS:
                raise LogError(f"line {lineno}: unknown queue kind {queue!r}")
            values["queue"] = queue
        log.events.append(Event(kind, values.pop("t"), values.pop("pane"), values))
    return log


def queue_maxima(app):
    """Highest high-water mark and drop count per (pane, kind) over a log's `queue` lines."""
    maxima = {}
    for event in app.of("queue"):
        key = (event.pane, event.values["queue"])
        hwm, dropped = maxima.get(key, (0, 0))
        maxima[key] = (max(hwm, event.values["hwm"]), max(dropped, event.values["dropped"]))
    return maxima


def format_injection(injection):
    """The injection-log line for `injection`; an empty char is written as '-'."""
    char = injection.char or "-"
    return f"inject t={injection.t} seq={injection.seq} kind={injection.kind} char={char}\n"


def parse_injections(text):
    """Parses an injection log, in injection order."""
    injections = []
    for lineno, line in enumerate(_lines(text), start=1):
        kind, fields = _split(line, lineno)
        if kind != "inject":
            raise LogError(f"line {lineno}: unknown line {kind!r}")
        if fields.get("kind") not in INJECTION_KINDS:
            raise LogError(f"line {lineno}: unknown injection kind {fields.get('kind')!r}")
        char = fields.get("char", "-")
        injections.append(
            Injection(
                _int(fields, "t", lineno),
                _int(fields, "seq", lineno),
                fields["kind"],
                "" if char == "-" else char,
            )
        )
    return injections
