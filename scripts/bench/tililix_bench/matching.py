"""Pairs injected keys with what the app logged; latencies are in µs.

Every app event carries its pane. Only the events of the pane that
received the injected keys (the typing pane) are used. The n-th injected
letter must produce the n-th echo byte and the n-th letter write in that
pane, each carrying the injected letter. A gap or a mismatch makes the run
invalid, and an invalid run is never reported.
"""

from .stats import Censored

CTRL_C = 0x03


class InvalidRun(Exception):
    """The logs do not line up with the injections; the run is discarded."""


def _latency(injection, t):
    """Time from `injection` to an app event at `t`; an earlier event means the two clocks differ."""
    if t < injection.t:
        raise InvalidRun(
            f"event at {t} precedes injection seq {injection.seq} at {injection.t}: clocks differ"
        )
    return t - injection.t


def echo_latencies(injections, app, pane):
    """(key → PTY write, key → echo painted) samples for every injected letter in `pane`."""
    keys = [i for i in injections if i.kind == "key"]
    echoes = sorted(app.of("echo", pane), key=lambda e: e.values["idx"])
    writes = [w for w in app.of("ptyw", pane) if ord("a") <= w.values["b0"] <= ord("z")]
    if len(echoes) != len(keys):
        raise InvalidRun(f"{len(keys)} keys injected, {len(echoes)} echoed in pane {pane}")
    if len(writes) != len(keys):
        raise InvalidRun(f"{len(keys)} keys injected, {len(writes)} written to pane {pane}'s PTY")
    frames = sorted(app.of("frame", pane), key=lambda f: f.values["counter"])
    presented = {p.values["counter"]: p.t for p in app.of("present", pane)}
    to_write, to_paint = [], []
    f = 0
    for n, (key, echo, write) in enumerate(zip(keys, echoes, writes), start=1):
        if echo.values["idx"] != n:
            raise InvalidRun(f"echo index {echo.values['idx']} where {n} was expected")
        if echo.values["byte"] != key.char:
            raise InvalidRun(f"echo {n} is {echo.values['byte']!r}, key seq {key.seq} typed {key.char!r}")
        if write.values["b0"] != ord(key.char):
            raise InvalidRun(
                f"PTY write {n} is {chr(write.values['b0'])!r}, key seq {key.seq} typed {key.char!r}"
            )
        while f < len(frames) and frames[f].values["echo"] < n:
            f += 1
        if f == len(frames):
            raise InvalidRun(f"echo {n} (key seq {key.seq}) was never painted")
        painted = presented.get(frames[f].values["counter"], frames[f].t)
        to_write.append(_latency(key, write.t))
        to_paint.append(_latency(key, painted))
    return to_write, to_paint


SMOKE_KINDS = ("key", "ptyw", "echo", "frame", "marker")


def injected_pane(app):
    """The one pane the injected keys reached (from the app's key events)."""
    panes = sorted({k.pane for k in app.of("key")})
    if len(panes) != 1:
        raise InvalidRun(f"keys reached panes {panes}, expected exactly one")
    return panes[0]


def ctrl_c_latencies(injections, app, pane, with_marker):
    """(Ctrl+C → PTY write, Ctrl+C → prompt marker) samples in `pane`; the second is empty unless `with_marker`.

    A marker counts only if it is parsed after the Ctrl+C reached the PTY and
    before the next setup injection, which starts the next cycle's command.
    When a `timeout` injection follows a Ctrl+C, the runner gave up waiting
    for that cycle's prompt: its marker sample, and its write sample if the
    write never came before the next cycle, are Censored at the time it gave up.
    """
    writes = [w for w in app.of("ptyw", pane) if w.values["b0"] == CTRL_C]
    markers = sorted(m.t for m in app.of("marker", pane))
    to_write, to_marker = [], []
    w = 0
    for i, injection in enumerate(injections):
        if injection.kind != "ctrl-c":
            continue
        later = injections[i + 1:]
        deadline = next((x.t for x in later if x.kind == "setup"), None)
        gave_up = later[0].t if later and later[0].kind == "timeout" else None
        while w < len(writes) and writes[w].t < injection.t:
            w += 1
        written = writes[w].t if w < len(writes) else None
        if gave_up is not None:
            if written is not None and (deadline is None or written < deadline):
                to_write.append(written - injection.t)
                w += 1
            else:
                to_write.append(Censored(gave_up - injection.t))
            if with_marker:
                to_marker.append(Censored(gave_up - injection.t))
            continue
        if written is None:
            raise InvalidRun(f"Ctrl+C seq {injection.seq} never reached pane {pane}'s PTY")
        w += 1
        to_write.append(written - injection.t)
        if not with_marker:
            continue
        marker = next((t for t in markers if t > written), None)
        if marker is None or (deadline is not None and marker > deadline):
            raise InvalidRun(f"no prompt marker after Ctrl+C seq {injection.seq} before the next cycle")
        to_marker.append(marker - injection.t)
    return to_write, to_marker


def smoke_problems(injections, app):
    """What a smoke run lacks: missing event kinds, else the first pairing failure; empty when all works."""
    missing = [kind for kind in SMOKE_KINDS if not app.of(kind)]
    if missing:
        return [f"no {kind} events" for kind in missing]
    try:
        pane = injected_pane(app)
        echo_latencies(injections, app, pane)
        ctrl_c_latencies(injections, app, pane, with_marker=True)
    except InvalidRun as e:
        return [str(e)]
    return []
